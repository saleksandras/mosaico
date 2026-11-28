# Set up Whisper on your Mac for Mosaic

Mosaic sends each push-to-talk recording over your local network to `whisper-server` on your Mac. The Mac transcribes the clip and returns the text to the board. Connect both devices to the same trusted LAN before starting.

## 1. Install the server

In Terminal, run the following Homebrew command. The package includes the `whisper-server` executable. [Homebrew formula](https://formulae.brew.sh/formula/whisper.cpp)

```sh
brew install whisper.cpp
```

## 2. Download the model

Download the multilingual `small` model once (about 488 MB). It supports dictation in English and Lithuanian. [Model download](https://huggingface.co/ggerganov/whisper.cpp/blob/main/ggml-small.bin)

```sh
mkdir -p ~/whisper-models
curl -fL --retry 3 \
  -o ~/whisper-models/ggml-small.bin \
  https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin
```

## 3. Start the server on your LAN

Find your Mac’s IPv4 address in **System Settings → Wi-Fi → Details → TCP/IP**. Replace the example address `192.168.1.187` below with the address shown there.

```sh
whisper-server -m ~/whisper-models/ggml-small.bin \
  --host 192.168.1.187 --port 8080 -l auto
```

Keep that Terminal window open and your Mac awake while using transcription. If macOS asks whether to allow incoming connections for the server, choose **Allow**. [Server options](https://github.com/ggml-org/whisper.cpp/tree/master/examples/server)

## 4. Connect Mosaic and dictate

1. Tap the face to open the dashboard, swipe up, and open **Settings → Transcription server**.
2. Enter the same Mac IPv4 address and tap **Save**. Mosaic uses port `8080` by default. If you started the server on a different port, include it, for example `192.168.1.187:9000`. Mosaic remembers the address across restarts.
3. Return to the face or dashboard. Hold **AI**, speak a sentence, then release. The transcript appears beneath the face. Swipe to read a longer result or tap to dismiss it.

Mosaic records up to 15 seconds of 16 kHz, 16-bit mono audio in PSRAM. Reaching the limit starts transcription automatically. Tapping the screen while recording cancels the clip. The firmware discards the audio when the request finishes.

## Test the server independently

In a second Terminal window, run this command with a recorded WAV file and the same IP and port. A successful response contains a JSON `text` field with the words you spoke.

```sh
curl --fail -F file=@voice.wav -F response_format=json -F language=auto \
  http://192.168.1.187:8080/inference
```

The Rust firmware captures audio in [voice.rs](main/voice.rs) and handles the WAV upload and response in [whisper.rs](main/whisper.rs). Transcripts use the Montserrat font bundled with LVGL under the SIL Open Font License.
