use std::collections::BTreeMap;
type Edits = BTreeMap<usize, Vec<usize>>;
const M: u64 = 1024 * 1024;
const MAX_HYDRATED_AUDIO_BYTES: u64 = 64 * M;
struct FileAudioDurations;
impl FileAudioDurations {
    fn responses_samples(&self, n: &u64) -> u64 {
        n / 2
    }
}
#[derive(Clone)]
enum ResponseItem {
    FunctionCallOutput { a: Vec<u64> },
    CustomToolCallOutput { a: Vec<u64> },
    User(Vec<u64>),
}
impl ResponseItem {
    fn audio_parts(&self) -> impl DoubleEndedIterator<Item = (usize, &u64)> + Clone {
        match self {
            Self::FunctionCallOutput { a } | Self::CustomToolCallOutput { a } | Self::User(a) => {
                a.iter().enumerate()
            }
        }
    }
}
// Avoid replacing the entire prefix for each new small tool result.
// Only use the lower target after crossing the hard limit, and never
// evict additional user audio, pending uploads or unsampled results.
const TOOL_AUDIO_TARGET_BYTES: u64 = MAX_HYDRATED_AUDIO_BYTES * 3 / 4;

fn sampling_audio_edits<'a>(
    items: impl DoubleEndedIterator<Item = &'a ResponseItem> + ExactSizeIterator + Clone,
    durations: &FileAudioDurations,
    required: impl Fn(usize) -> bool,
) -> Edits {
    let overflow = excess_audio(items.clone(), durations, &required);
    if overflow.is_empty() {
        return overflow;
    }
    for item in items.clone() {
        if !matches!(
            item,
            ResponseItem::FunctionCallOutput { .. } | ResponseItem::CustomToolCallOutput { .. }
        ) && item.audio_parts().next().is_some()
        {
            return overflow;
        }
    }
    audio_edits_for_budget(items, durations, required, TOOL_AUDIO_TARGET_BYTES)
}

fn excess_audio<'a>(
    items: impl DoubleEndedIterator<Item = &'a ResponseItem> + ExactSizeIterator + Clone,
    durations: &FileAudioDurations,
    required: impl Fn(usize) -> bool,
) -> Edits {
    audio_edits_for_budget(items, durations, required, MAX_HYDRATED_AUDIO_BYTES)
}

fn audio_edits_for_budget<'a>(
    items: impl DoubleEndedIterator<Item = &'a ResponseItem> + ExactSizeIterator + Clone,
    durations: &FileAudioDurations,
    required: impl Fn(usize) -> bool,
    budget: u64,
) -> Edits {
    let mut remaining = budget;
    let mut edits = Edits::new();
    // Current uploads and unsampled tool results must reach Responses together,
    // even when conservative estimates alone would exclude one of them.
    for reserve in [true, false] {
        for (item_index, item) in items.clone().enumerate().rev() {
            if required(item_index) != reserve {
                continue;
            }
            for (part_index, audio) in item.audio_parts().rev() {
                let cost = durations.responses_samples(audio).saturating_mul(2);
                // A lone recording is subject to the provider's own validation.
                if reserve || remaining == budget || cost <= remaining {
                    remaining = remaining.saturating_sub(cost);
                } else {
                    edits.entry(item_index).or_default().push(part_index);
                }
            }
        }
    }
    edits
}

fn tool(n: u64) -> ResponseItem {
    ResponseItem::FunctionCallOutput { a: vec![n] }
}
fn run(v: &[ResponseItem], pending: usize) -> Edits {
    sampling_audio_edits(v.iter(), &FileAudioDurations, |i| i >= pending)
}
#[test]
fn boundary() {
    assert!(run(&[tool(32 * M), tool(32 * M)], 1).is_empty());
}
#[test]
fn preserve_user() {
    let v = [ResponseItem::User(vec![10 * M]), tool(52 * M), tool(4 * M)];
    assert_eq!(
        run(&v, 2),
        excess_audio(v.iter(), &FileAudioDurations, |i| i >= 2)
    );
}
#[test]
fn pending() {
    assert!(run(&[tool(64 * M), tool(6 * M)], 0).is_empty());
}
#[test]
fn newest() {
    assert_eq!(
        run(&[tool(20 * M), tool(55 * M)], 2),
        Edits::from([(0, vec![0])])
    );
}
#[test]
fn custom() {
    assert_eq!(
        run(
            &[
                ResponseItem::CustomToolCallOutput {
                    a: vec![4 * M, 15 * M, 42 * M]
                },
                tool(5 * M)
            ],
            1
        ),
        Edits::from([(0, vec![1, 0])])
    );
}
#[test]
fn repeated() {
    for patch in [false, true] {
        let mut v = vec![tool(M / 2); 128];
        let mut count = 0;
        for _ in 0..15 {
            let n = v.len();
            v.extend(vec![tool(M / 2); 3]);
            let drop = if patch {
                run(&v, n)
            } else {
                excess_audio(v.iter(), &FileAudioDurations, |i| i >= n)
            };
            if !drop.is_empty() {
                count += 1;
            }
            for i in drop.keys().rev() {
                assert!(*i < n);
                v.remove(*i);
            }
            assert!(v.len() <= 128);
        }
        println!("patched={patch} replacements={count}");
        assert_eq!(count, if patch { 2 } else { 15 });
    }
}
