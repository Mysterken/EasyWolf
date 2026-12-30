# wolf-video

Video decoders of the EasyWolf engine and the player that paces them by the engine's 60 Hz frames. A video is opened from its bytes, so the crate uses no operating system API, thread or clock, and it forbids `unsafe` code.

## Formats

| Container | Contents |
| :--- | :--- |
| Ogg (`.ogv`) | Theora pictures, decoded by this crate |
| MP4 (`.mp4`) | H.264 pictures (`rusty_h264-decoder`) with an optional AAC track (`symphonia`) |
| AVI (`.avi`) | Uncompressed 24 or 32-bit pictures |

The format is told from the first bytes, not from the file name.

## Main types

- `Video`: opens a file, seeks to a frame and gives its pixels as RGBA or as YUV planes, plus the decoded audio track.
- `VideoPlayer`: plays a `Video` with speed, pause and seek, one engine frame at a time.
- `PlaybackClock` and `seq_to_frame`: the same clock for a front end that decodes on its own thread (not on `wasm32`).

The `test-support` feature adds `fixtures`, small videos built in code for tests.
