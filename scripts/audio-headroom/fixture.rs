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
// As in arazorda/codex@40bf4eb, share the space available to sampled
// tool audio between recent clips and future calls. Start from the hard
// limit's exact decisions so extra eviction never displaces a user clip.
fn sampling_audio_edits<'a>(
    items: impl DoubleEndedIterator<Item = &'a ResponseItem> + ExactSizeIterator + Clone,
    durations: &FileAudioDurations,
    required: impl Fn(usize) -> bool,
    sampled_tool: impl Fn(usize) -> bool,
) -> Edits {
    let mut edits = excess_audio(items.clone(), durations, &required);
    if !edits.keys().copied().any(&sampled_tool) {
        return edits;
    }

    let mut available = MAX_HYDRATED_AUDIO_BYTES;
    let mut recent = Vec::new();
    for (i, item) in items.enumerate().rev() {
        let eligible = sampled_tool(i) && !required(i);
        let mut removed = edits.get(&i).into_iter().flatten().copied().peekable();
        for (part, audio) in item.audio_parts().rev() {
            if removed.next_if_eq(&part).is_some() {
                continue;
            }
            let cost = durations.responses_samples(audio).saturating_mul(2);
            if eligible {
                recent.push((i, part, cost));
            } else {
                available = available.saturating_sub(cost);
            }
        }
    }

    // Keep a prefix of the newest surviving occurrences, including at
    // least one if it fit. Don't backfill gaps with older, shorter clips.
    let mut used = 0_u64;
    for (rank, (i, part, cost)) in recent.into_iter().enumerate() {
        used = used.saturating_add(cost);
        if rank > 0 && used > available / 2 {
            edits.entry(i).or_default().push(part);
        }
    }
    for parts in edits.values_mut() {
        parts.sort_unstable_by(|a, b| b.cmp(a));
    }
    edits
}

fn excess_audio<'a>(
    items: impl DoubleEndedIterator<Item = &'a ResponseItem> + ExactSizeIterator + Clone,
    durations: &FileAudioDurations,
    required: impl Fn(usize) -> bool,
) -> Edits {
    let mut remaining = MAX_HYDRATED_AUDIO_BYTES;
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
                if reserve || remaining == MAX_HYDRATED_AUDIO_BYTES || cost <= remaining {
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
    sampling_audio_edits(
        v.iter(),
        &FileAudioDurations,
        |i| i >= pending,
        |i| i < pending && !matches!(v[i], ResponseItem::User(_)),
    )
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
        assert_eq!(count, if patch { 1 } else { 15 });
    }
}

#[test]
fn large_required_batch_retains_newest_fitting_part_in_both_orders() {
    let sec = 48000;
    for (order, kept) in [
        ([30, 200, 30, 200, 30, 200], 4),
        ([200, 30, 200, 30, 200, 30], 5),
    ] {
        let v = [
            ResponseItem::FunctionCallOutput {
                a: order.map(|n| n * sec).to_vec(),
            },
            ResponseItem::FunctionCallOutput {
                a: vec![215 * sec; 6],
            },
        ];
        let expected = (0..6).rev().filter(|i| *i != kept).collect();
        assert_eq!(run(&v, 1), Edits::from([(0, expected)]));
    }
}
#[test]
fn user_recording_does_not_disable_tool_headroom() {
    for user in [false, true] {
        let mut v = vec![];
        if user {
            v.push(ResponseItem::User(vec![48000]));
        }
        let mut replacements = 0;
        for _ in 0..13 {
            let pending = v.len();
            v.push(tool(144 * 48000));
            let drop = run(&v, pending);
            if !drop.is_empty() {
                replacements += 1;
            }
            for i in drop.keys().rev() {
                assert!(*i < pending);
                assert!(!matches!(v[*i], ResponseItem::User(_)));
                v.remove(*i);
            }
        }
        assert_eq!(replacements, 1);
    }
}
#[test]
fn no_extra_eviction_when_only_user_history_overflows() {
    let v = [
        ResponseItem::User(vec![60 * M]),
        tool(4 * M),
        tool(4 * M),
        tool(30 * M),
    ];
    assert_eq!(run(&v, 3), Edits::from([(0, vec![0])]));
}
#[test]
fn extra_eviction_respects_unknown_and_unsampled_history() {
    let v = [
        tool(60 * M),
        tool(8 * M),
        tool(8 * M),
        tool(25 * M),
        tool(10 * M),
        tool(4 * M),
    ];
    let edits = sampling_audio_edits(v.iter(), &FileAudioDurations, |i| i == 5, |i| i < 3);
    assert_eq!(edits, Edits::from([(0, vec![0]), (1, vec![0])]));
}
#[test]
fn variable_lengths_keep_stock_occurrences_or_a_subset() {
    let mut seed = 51u64;
    for _ in 0..1000 {
        let mut v = vec![];
        for _ in 0..8 {
            let mut a = vec![];
            for _ in 0..3 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                a.push(48000 * (1 + (seed >> 32) % 220));
            }
            v.push(ResponseItem::FunctionCallOutput { a });
        }
        let stock = excess_audio(v.iter(), &FileAudioDurations, |i| i == 7);
        let extra = run(&v, 7);
        assert!(!extra.contains_key(&7));
        for (i, parts) in &stock {
            assert!(parts.iter().all(|p| extra[i].contains(p)));
        }
        for parts in extra.values() {
            assert!(parts.windows(2).all(|p| p[0] > p[1]));
        }
    }
}
