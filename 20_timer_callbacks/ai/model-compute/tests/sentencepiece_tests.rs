// SPDX-License-Identifier: MIT OR Apache-2.0

use model_compute::sentencepiece::{
    BpeMerge, Error, Tokenizer, TrieEdge, TrieNode, VocabularyEntry,
};

fn tokenizer<'v>(vocabulary: &'v [VocabularyEntry<'v>]) -> Tokenizer<'v, 'static> {
    let nodes = Box::leak(
        vec![
            TrieNode::default();
            1 + vocabulary
                .iter()
                .map(|token| token.text.len())
                .sum::<usize>()
        ]
        .into_boxed_slice(),
    );
    let edges = Box::leak(
        vec![TrieEdge::default(); vocabulary.iter().map(|token| token.text.len()).sum()]
            .into_boxed_slice(),
    );
    Tokenizer::new(vocabulary, nodes, edges).unwrap()
}

fn encode(tokenizer: &Tokenizer<'_, '_>, text: &str, output: &mut [u32]) -> Result<usize, Error> {
    let spaces = text.bytes().filter(|byte| *byte == b' ').count();
    let length = 3 + text.len() + spaces * 2;
    let mut normalized = vec![0; length];
    let mut scores = vec![0.0; length + 1];
    let mut previous = vec![0; length + 1];
    let mut back_tokens = vec![0; length + 1];
    tokenizer.encode(
        text,
        &mut normalized,
        &mut scores,
        &mut previous,
        &mut back_tokens,
        output,
    )
}

#[test]
fn tinyllama_chat_encodes_role_text_and_byte_fallback() {
    let spellings = [
        "<s>", "</s>", "▁", "<", "|", ">", "u", "s", "e", "r", "a", "i", "t", "n", "h", "<0x0A>",
        "<0x21>",
    ];
    let vocab: Vec<_> = spellings
        .iter()
        .enumerate()
        .map(|(index, text)| VocabularyEntry {
            text,
            score: 0.0,
            token_type: if index < 2 {
                3
            } else if index >= 15 {
                6
            } else {
                1
            },
        })
        .collect();
    let tokenizer = tokenizer(&vocab);
    let merges = [BpeMerge {
        left: 0,
        right: 0,
        rank: 0,
    }];
    let mut tokens = [u32::MAX; 64];
    let mut normalized = [0; 64];
    let mut previous = [0; 64];
    let mut back_tokens = [0; 64];
    let count = tokenizer
        .encode_tinyllama_chat(
            "hi!",
            &merges,
            &mut normalized,
            &mut previous,
            &mut back_tokens,
            &mut tokens,
        )
        .unwrap();
    assert_eq!(tokens[0], 0);
    assert_eq!(tokens[..count].iter().filter(|&&id| id == 1).count(), 1);
    let mut decoded = [0; 64];
    let used = tokenizer.decode(&tokens[..count], &mut decoded).unwrap();
    assert_eq!(&decoded[..used], b" <|user|>\nhi! \n<|assistant|>");
    for special in ["<s>", "</s>", "<unk>"] {
        assert_eq!(
            tokenizer.encode_tinyllama_chat(
                special,
                &merges,
                &mut normalized,
                &mut previous,
                &mut back_tokens,
                &mut tokens
            ),
            Err(Error::SpecialTokenInPrompt)
        );
    }
    let mut unchanged = [9; 1];
    assert_eq!(
        tokenizer.decode(&[2, 2], &mut unchanged),
        Err(Error::ScratchTooSmall)
    );
    assert_eq!(unchanged, [9]);
    assert_eq!(
        tokenizer.decode(&[u32::MAX], &mut unchanged),
        Err(Error::InvalidVocabulary)
    );
    assert_eq!(unchanged, [9]);
}

#[test]
fn tinyllama_chat_uses_merge_rank_and_rejects_invalid_tables() {
    let spellings = [
        "<s>", "</s>", "▁", "<", "|", ">", "u", "s", "e", "r", "a", "i", "t", "n", "b", "c", "ab",
        "bc", "<0x0A>",
    ];
    let vocab: Vec<_> = spellings
        .iter()
        .enumerate()
        .map(|(index, text)| VocabularyEntry {
            text,
            score: 0.0,
            token_type: if index < 2 {
                3
            } else if index == 18 {
                6
            } else {
                1
            },
        })
        .collect();
    let tokenizer = tokenizer(&vocab);
    let mut normalized = [0; 128];
    let mut ends = [0; 128];
    let mut next = [0; 128];
    let mut output = [0; 128];
    let ranked = [
        BpeMerge {
            left: 10,
            right: 14,
            rank: 2,
        },
        BpeMerge {
            left: 14,
            right: 15,
            rank: 1,
        },
    ];
    let count = tokenizer
        .encode_tinyllama_chat(
            "abc",
            &ranked,
            &mut normalized,
            &mut ends,
            &mut next,
            &mut output,
        )
        .unwrap();
    assert!(output[..count].windows(2).any(|pair| pair == [10, 17]));
    let tied = [
        BpeMerge {
            rank: 1,
            ..ranked[0]
        },
        ranked[1],
    ];
    let count = tokenizer
        .encode_tinyllama_chat(
            "abc",
            &tied,
            &mut normalized,
            &mut ends,
            &mut next,
            &mut output,
        )
        .unwrap();
    assert!(output[..count].windows(2).any(|pair| pair == [16, 15]));
    let invalid = [
        vec![],
        vec![ranked[1], ranked[0]],
        vec![ranked[0], ranked[0]],
        vec![BpeMerge {
            left: 19,
            right: 0,
            rank: 0,
        }],
        vec![BpeMerge {
            left: 10,
            right: 15,
            rank: 0,
        }],
    ];
    for merges in &invalid[..4] {
        assert_eq!(
            tokenizer.encode_tinyllama_chat(
                "abc",
                merges,
                &mut normalized,
                &mut ends,
                &mut next,
                &mut output
            ),
            Err(Error::InvalidMerges)
        );
    }
    assert_eq!(
        tokenizer.encode_tinyllama_chat(
            "ac",
            &invalid[4],
            &mut normalized,
            &mut ends,
            &mut next,
            &mut output
        ),
        Err(Error::InvalidMerges)
    );
    assert_eq!(
        tokenizer.encode_tinyllama_chat(
            "abc",
            &ranked,
            &mut [0; 2],
            &mut ends,
            &mut next,
            &mut output
        ),
        Err(Error::ScratchTooSmall)
    );
    assert_eq!(
        tokenizer.encode_tinyllama_chat(
            "abc",
            &ranked,
            &mut normalized,
            &mut ends,
            &mut next,
            &mut [0; 1]
        ),
        Err(Error::ScratchTooSmall)
    );
}

#[test]
fn unigram_uses_global_score_not_greedy_longest_match() {
    let vocab = [
        VocabularyEntry {
            text: "▁",
            score: -1.0,
            token_type: 1,
        },
        VocabularyEntry {
            text: "▁a",
            score: -3.0,
            token_type: 1,
        },
        VocabularyEntry {
            text: "a",
            score: -1.0,
            token_type: 1,
        },
        VocabularyEntry {
            text: "b",
            score: -3.0,
            token_type: 1,
        },
        VocabularyEntry {
            text: "▁ab",
            score: -8.0,
            token_type: 1,
        },
    ];
    let tokenizer = tokenizer(&vocab);
    let mut output = [u32::MAX; 4];
    let count = encode(&tokenizer, "ab", &mut output).unwrap();
    assert_eq!(&output[..count], &[0, 2, 3]);
}

#[test]
fn prepends_space_marker_replaces_spaces_and_handles_unicode() {
    let vocab = [
        VocabularyEntry {
            text: "▁",
            score: -1.0,
            token_type: 1,
        },
        VocabularyEntry {
            text: "hello",
            score: -1.0,
            token_type: 1,
        },
        VocabularyEntry {
            text: "▁world",
            score: -1.0,
            token_type: 1,
        },
        VocabularyEntry {
            text: "▁世界",
            score: -1.0,
            token_type: 1,
        },
        VocabularyEntry {
            text: "▁hello",
            score: -1.0,
            token_type: 1,
        },
    ];
    let tokenizer = tokenizer(&vocab);
    let mut output = [u32::MAX; 8];
    let count = encode(&tokenizer, "hello world", &mut output).unwrap();
    assert_eq!(&output[..count], &[4, 2]);
    let count = encode(&tokenizer, "世界", &mut output).unwrap();
    assert_eq!(&output[..count], &[3]);
    assert_eq!(encode(&tokenizer, "", &mut []), Ok(0));
}

#[test]
fn excludes_control_tokens_and_reports_uncovered_input_without_output_changes() {
    let vocab = [
        VocabularyEntry {
            text: "▁",
            score: -1.0,
            token_type: 1,
        },
        VocabularyEntry {
            text: "<s>",
            score: 100.0,
            token_type: 3,
        },
    ];
    let tokenizer = tokenizer(&vocab);
    let mut output = [77; 4];
    assert_eq!(
        encode(&tokenizer, "<s>", &mut output),
        Err(Error::NoSegmentation)
    );
    assert_eq!(output, [77; 4]);
}

#[test]
fn rejects_short_workspaces_and_non_finite_scores() {
    let vocab = [VocabularyEntry {
        text: "▁x",
        score: -1.0,
        token_type: 1,
    }];
    let mut nodes = [TrieNode::default(); 5];
    let mut edges = [TrieEdge::default(); 4];
    let tokenizer = Tokenizer::new(&vocab, &mut nodes, &mut edges).unwrap();
    let mut output = [9; 1];
    assert_eq!(
        tokenizer.encode(
            "x",
            &mut [0; 4],
            &mut [0.0; 4],
            &mut [0; 4],
            &mut [0; 4],
            &mut output
        ),
        Err(Error::ScratchTooSmall)
    );
    assert_eq!(output, [9]);
    assert_eq!(
        tokenizer.encode(
            "x",
            &mut [0; 4],
            &mut [0.0; 5],
            &mut [0; 5],
            &mut [0; 5],
            &mut []
        ),
        Err(Error::ScratchTooSmall)
    );
    assert_eq!(output, [9]);
    let invalid = [VocabularyEntry {
        text: "▁",
        score: f32::NAN,
        token_type: 1,
    }];
    assert_eq!(
        Tokenizer::new(
            &invalid,
            &mut [TrieNode::default(); 8],
            &mut [TrieEdge::default(); 8]
        )
        .err(),
        Some(Error::InvalidVocabulary)
    );
}

#[test]
fn duplicate_pieces_choose_highest_score_and_trie_capacity_is_checked() {
    let vocab = [
        VocabularyEntry {
            text: "▁x",
            score: -3.0,
            token_type: 1,
        },
        VocabularyEntry {
            text: "▁x",
            score: -1.0,
            token_type: 1,
        },
    ];
    let tokenizer = tokenizer(&vocab);
    let mut output = [0; 2];
    let count = encode(&tokenizer, "x", &mut output).unwrap();
    assert_eq!(&output[..count], &[1]);
    assert_eq!(
        Tokenizer::new(
            &vocab,
            &mut [TrieNode::default(); 1],
            &mut [TrieEdge::default(); 1]
        )
        .err(),
        Some(Error::TrieTooSmall)
    );
}
