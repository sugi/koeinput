# Final text accuracy results

Date: 2026-12-25. Raw outputs are in `work/results/` (not in git). This file has aggregate numbers only.

Goal: fewer errors in the final text, mainly in technical terms, with Cohere Transcribe 2.0 as the final-stage model. parakeet-ja keeps producing the partial text.

## Setup

- Machine and recordings: the same as in [m4-results.md](m4-results.md#setup): Intel Core i9-12900T, CPU only, `threads = 8`; 25 read sentences with references, 12 free-speech clips and 5 noise clips from one speaker.
- Program: release builds of `koeinput transcribe` with sherpa-onnx 2.0.4, run by `tools/measure-m4` at nice 10. Mode `split1000` uses parakeet-ja for the final text, mode `cohere2` uses Cohere Transcribe 2.0. Both use the default settings otherwise.
- "Terms" counts the 46 technical terms in the references, ignoring case.

## Margins around each chunk

Before, a chunk of the final text was decoded with 0.1 s of audio before and after the speech that the VAD found. Now it gets 0.3 s before and 0.5 s of silence at the end, and 0.5 s of audio after it. The last figure was later raised to 0.8 s, see [below](#decoding-during-the-recording).

| Final text from | Margins | CER (95% interval) | Items with Latin letters | Other items | Terms | Noise clips with text |
|---|---|---|---|---|---|---|
| parakeet-ja | before | 28.8% (22–35) | 34.5% | 2.4% | 14/46 | 2 of 5 |
| parakeet-ja | now | 27.9% (22–34) | 33.3% | 3.0% | 14/46 | 2 of 5 |
| Cohere Transcribe 2.0 | before | 22.2% (16–29) | 26.9% | 0.6% | 18/46 | 2 of 5 |
| Cohere Transcribe 2.0 | now | 17.2% (11–23) | 20.8% | 0.6% | 20/46 | 2 of 5 |

- The change for the other items with parakeet-ja is one character of 164.
- Cause of the missing words at the end of a chunk: the audio was complete. In the longest recording, the first chunk contains the words that were missing, and parakeet-ja wrote them. Cohere Transcribe 2.0 stops early when there is little quiet audio after the last word. With the same chunk, 0.1 s of audio plus 0.5 s of silence, or 0.5 s of audio alone, still lost words; 0.5 s of audio plus 0.5 s of silence, or 0.7 s of audio, did not.
- That recording is a single case. The margins were chosen on the same recordings that measure them.
- Other work ran on the machine during these runs, so they say nothing about latency.

## Cohere Transcribe 2.0 in the catalog

- `koeinput model install cohere-transcribe-2` downloads 7 files, about 2.1 GB, from a fixed revision. The installed files match the catalog's checksums, both from the network and from a local directory.
- The process needs up to 3.1 GiB with both models loaded. The older `cohere-transcribe` needed 4.4 GiB ([m4-results.md](m4-results.md)).

## Decoding during the recording

A chunk is now decoded as soon as the pause after it is long enough, while the recording goes on. `transcribe --realtime` feeds a file at recording speed, so it measures this as it happens in daily use. One run over all 42 clips; other programs used 0.5 CPUs on average.

| Cohere Transcribe 2.0, no load | p50 | p90 | Longest |
|---|---|---|---|
| End of the audio to the final text | 0.59 s | 0.91 s | 1.44 s |
| Longest update in a clip, during which the partial text waits | not computed | 0.23 s | 0.34 s |

- The daemon records 250 ms more after the key is released, so expect about 1.2 s at the 90th percentile. The target is 2 s. This sum was not measured in the daemon.
- Partial text is due every 0.5 s. With the longest update on top it stays below 1 s.
- At full speed instead of recording speed (mode `cohere2`), the final text took 1.47 s at p90, because the decodes have no recording time to use.
- Not measured: the same with every CPU busy.

The early decode ends the last chunk soon after its speech instead of at the end of the recording. With 0.5 s of audio after the speech, two read sentences that end with a long pause then lost their last characters. In a comparison of 0.5 to 1.0 s of audio, both were complete from 0.7 s on, and with 1.0 s the model repeated a short phrase in one free-speech clip. The margin is now 0.8 s.

| Final text from | CER (95% interval) | Items with Latin letters | Other items | Terms | Noise clips with text |
|---|---|---|---|---|---|
| parakeet-ja | 28.2% (22–34) | 33.6% | 3.0% | 14/46 | 2 of 5 |
| Cohere Transcribe 2.0 | 17.9% (12–24) | 21.7% | 0.6% | 20/46 | 2 of 5 |

The early decode does not depend on the final model, but only Cohere Transcribe 2.0 was measured at recording speed. With parakeet-ja, one of the 25 read sentences now has a `。` in the middle; before these changes none had.

The difference from 17.2% above comes from one sentence, where the model wrote the name sherpa-onnx in katakana instead of wrongly spelled Latin letters. Both are wrong.

## Term list

Technical terms are now replaced by their reading, from the built-in list `data/terms.tsv` and the user's own `terms.tsv`. The author of the built-in list had no access to the recordings, the references or the recognized text. But the task description they worked from gave examples, and four of those came from these sentences: `cargo test`, `git worktree`, `systemd` and Rust in "Rust bindings". The recognizer is unchanged.

| Final text from | Terms | CER (95% interval) | Items with Latin letters | Other items | Terms found | Noise clips with text |
|---|---|---|---|---|---|---|
| parakeet-ja | none | 28.2% (22–34) | 33.6% | 3.0% | 14/46 | 2 of 5 |
| parakeet-ja | built-in | 19.2% (13–25) | 22.8% | 3.0% | 24/46 | 2 of 5 |
| Cohere Transcribe 2.0 | none | 17.9% (12–24) | 21.7% | 0.6% | 20/46 | 2 of 5 |
| Cohere Transcribe 2.0 | built-in | 9.9% (4–15) | 11.9% | 0.6% | 30/46 | 2 of 5 |
| Cohere Transcribe 2.0 | built-in and 12 user terms | 2.4% (1–4) | 2.8% | 0.6% | 42/46 | 2 of 5 |

- Those four examples make the built-in rows optimistic. With the four terms put back as they were recognized, Cohere Transcribe 2.0 has a CER of 12.8% and 26 of 46 terms. Some of the four would be in any such list, so a fair value lies between 9.9% and 12.8%.
- The goals were a CER of at most 10% and 35 of 46 terms. The built-in list alone reaches the first only with the four examples, and misses the second.
- The last row is optimistic. Its 12 user terms were written after reading the errors on these same sentences. It shows what registering your own terms can do, not what to expect on new text. They are not in the built-in list.
- With Cohere Transcribe 2.0, the built-in list changed 8 of the 25 read sentences and 3 of the 12 free-speech clips. Every change was right. No sentence without Latin letters and no noise clip changed.
- Still wrong with the built-in list: names that the model hears differently from their reading (sherpa-onnx), names written in Latin letters but spelled differently (whisper.cpp, WezTerm), and file or variable names (`LD_LIBRARY_PATH`).
- Context counts only inside one chunk. In one clip, ラスト stayed because nothing else in the clip pointed to Rust.

## New sentences

Date: 2026-12-26. The same speaker read 20 sentences that were not used for any change: 14 with 25 technical terms, and 6 ordinary ones with words that resemble a term in the list. The term list was finished before the sentences were written. One run per row, all 20 recordings kept.

| Final text from | Terms | CER (95% interval) | Items with Latin letters | Other items | Terms found |
|---|---|---|---|---|---|
| parakeet-ja, version 0.1.0 | none | 23.2% (18–29) | 27.4% | 10.3% | 6/25 |
| parakeet-ja | built-in | 19.1% (13–26) | 21.7% | 10.9% | 11/25 |
| Cohere Transcribe 2.0 | none | 11.2% (7–16) | 11.7% | 9.7% | 17/25 |
| Cohere Transcribe 2.0 | built-in | 7.1% (3–12) | 6.2% | 9.7% | 22/25 |

- With Cohere Transcribe 2.0, the built-in list changed no ordinary sentence.
- These are easier than the 25 sentences above: the terms are well known, and 24 of the 25 are in the list. The result does not cover terms outside the list.
- Two recordings have a problem of their own. One is about five times quieter than the rest, and one stops while the speaker is still talking. Without them, the first and last rows are 21.9% and 5.1%.
- Part of the CER of the ordinary sentences is spelling, such as kanji for kana or a digit for a kanji numeral, and one recording seems to contain a restart by the speaker.
- In the quiet recording the first word was lost. With the same audio amplified 3 or 8 times it was recognized. This is one recording; amplifying quiet input is not implemented.
