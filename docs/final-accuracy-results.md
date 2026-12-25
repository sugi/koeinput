# Final text accuracy results

Date: 2026-12-25. Raw outputs are in `work/results/` (not in git). This file has aggregate numbers only.

Goal: fewer errors in the final text, mainly in technical terms, with Cohere Transcribe 2.0 as the final-stage model. parakeet-ja keeps producing the partial text.

## Setup

- Machine and recordings: the same as in [m4-results.md](m4-results.md#setup): Intel Core i9-12900T, CPU only, `threads = 8`; 25 read sentences with references, 12 free-speech clips and 5 noise clips from one speaker.
- Program: release builds of `koeinput transcribe` with sherpa-onnx 2.0.4, run by `tools/measure-m4` at nice 10. Mode `split1000` uses parakeet-ja for the final text, mode `cohere2` uses Cohere Transcribe 2.0. Both use the default settings otherwise.
- "Terms" counts the 46 technical terms in the references, ignoring case.

## Margins around each chunk

Before, a chunk of the final text was decoded with 0.1 s of audio before and after the speech that the VAD found. Now it gets 0.3 s before, 0.5 s after and 0.5 s of silence at the end.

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
