#![cfg(test)]

use super::*;
use pretty_assertions::assert_eq;
use serde_json::json;

#[test_case::test_case(true; "user_message")]
#[test_case::test_case(false; "tool_output")]
fn audio_budget_evicts_the_matching_inline_transcript(user: bool) {
    let clip = json!({"type":"input_audio","audio_url":"data:audio/wav;base64,AA=="});
    let file = json!({"type":"input_audio","file_id":"file_old"});
    let label = json!({"type":"input_text","text":"Recordings"});
    let parts = json!([clip, file, label, clip, clip]);
    let item = if user {
        json!({"type":"message","role":"user","content":parts})
    } else {
        json!({"type":"function_call_output","call_id":"listen","output":parts})
    };
    let mut entry = ResponseItemEnvelope::new(serde_json::from_value(item).unwrap());
    let metadata = entry.metadata.get_or_insert_default();
    metadata
        .file_audio_transcripts
        .insert("file_old".into(), "old file".into());
    metadata.inline_audio_transcripts = vec![None, Some("evicted".into()), Some("retained".into())];
    let mut items = vec![entry];
    // Evict the middle recording and a file. Identical bytes cannot identify
    // the source, and the first missing transcript still takes up a slot.
    apply_edits(&mut items, BTreeMap::from([(0, vec![3, 1])]));
    let [entry] = items.as_slice() else {
        panic!("expected a retained item")
    };
    let body = serde_json::to_value(&entry.item).unwrap();
    assert_eq!(
        body[if user { "content" } else { "output" }],
        json!([clip, label, clip])
    );
    let metadata = entry.metadata.as_ref().unwrap();
    assert_eq!(
        metadata.inline_audio_transcripts,
        [None, Some("retained".into())]
    );
    assert!(metadata.file_audio_transcripts.is_empty());
}

fn synthetic_recording(seconds: u32) -> serde_json::Value {
    let audio_url = core_test_support::pcm16_wav_data_url(seconds * 24_000);
    json!({"type": "input_audio", "audio_url": audio_url})
}

#[test]
fn large_required_batch_keeps_the_latest_old_clip_that_fits() {
    let short = synthetic_recording(30);
    let long = synthetic_recording(200);
    let batch = vec![synthetic_recording(215); 6];
    let current: ResponseItem = serde_json::from_value(json!({
        "type": "function_call_output", "call_id": "current", "output": batch
    }))
    .unwrap();
    for (a, b, keep) in [(&short, &long, 4), (&long, &short, 5)] {
        let previous: ResponseItem = serde_json::from_value(json!({
            "type": "function_call_output", "call_id": "previous",
            "output": [a, b, a, b, a, b]
        }))
        .unwrap();
        let edits = sampling_audio_edits(
            [&previous, &current].into_iter(),
            &FileAudioDurations::default(),
            |i| i == 1,
            |i| i == 0,
        );
        let removed = (0..6).rev().filter(|i| *i != keep).collect::<Vec<_>>();
        assert_eq!(edits, BTreeMap::from([(0, removed)]));
    }
}

#[test]
fn user_audio_does_not_disable_sampled_tool_headroom() {
    let user: ResponseItem = serde_json::from_value(json!({
        "type": "message", "role": "user", "content": [synthetic_recording(1)]
    }))
    .unwrap();
    let tool: ResponseItem = serde_json::from_value(json!({
        "type": "custom_tool_call_output", "call_id": "listen",
        "output": [synthetic_recording(144)]
    }))
    .unwrap();
    // At clip ten, reserve the user recording and the newest tool result.
    // Of the nine sampled results, four fit in half the remaining space.
    let entries = std::iter::once(&user)
        .chain(std::iter::repeat_n(&tool, 10))
        .collect::<Vec<_>>();
    let edits = sampling_audio_edits(
        entries.into_iter(),
        &FileAudioDurations::default(),
        |i| i == 0 || i == 10,
        |i| (1..10).contains(&i),
    );
    let expected = (1..=5).map(|i| (i, vec![0])).collect::<Edits>();
    assert_eq!(edits, expected);
}
