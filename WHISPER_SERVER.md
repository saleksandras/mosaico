# Set up voice transcription and OpenAI answers on Mosaic

Choose **Settings → AI replies** to switch modes. The choice survives a restart.

- **Realtime voice** works without a Mac. Connect to Wi-Fi, [set up your OpenAI key](#5-enable-openai-answers-on-mosaic), then [select Realtime voice](#use-realtime-voice).
- **Text only** is the default. Follow steps 1–4 for transcription. Add a key in [step 5](#5-enable-openai-answers-on-mosaic) for written answers.

In **Text only**, Mosaic sends the recording to `whisper-server` on your Mac over the local network. Connect both devices to the same trusted network. With a key saved, Mosaic sends the transcript to OpenAI for a written reply.

The screenshots show the 480 × 480 simulator with example data. Use your Mac’s address and the QR code and fingerprint on your own Mosaic.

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
2. Enter your Mac’s IPv4 address from step 3 and tap **Save**. Mosaic uses port `8080` by default. If you chose another port, include it, for example `192.168.1.187:9000`. The saved address appears in Settings and survives a restart.
3. Return to the face or dashboard. Hold **AI**, say “Could you give me some advice?” and release. Look for your words beneath the face. Swipe the text to read more or tap to dismiss it.

| Open Transcription server | Enter your Mac’s IPv4 address | Check the transcript |
| --- | --- | --- |
| ![Settings with Transcription server in the second row](docs/screenshots/settings.png) | ![Transcription server showing 192.168.1.187:8080 and the Save button](docs/screenshots/transcription-server.png) | ![The face displays “Could you give me some advice?”](docs/screenshots/transcript.png) |

Mosaic records up to 15 seconds of 16 kHz, 16-bit mono audio in PSRAM. Reaching the limit starts transcription automatically. Tapping the screen while recording cancels the clip. The firmware releases the audio buffer after transcription. If no text appears, [test the server independently](#test-the-server-independently) before setting up answers.

## 5. Enable OpenAI answers on Mosaic

### One-time hardware setup

When upgrading, [flash the full firmware](README.md#flash-and-run) with `idf.py flash` so the partition table includes both key storage areas. An app-only flash cannot update the table. Keep Mosaic on stable power and connect to Wi-Fi.

1. Open **Settings → OpenAI API key**. If you see a QR code, [skip to key entry](#add-or-replace-a-key). If you see a storage warning, [check the message](#key-storage-warnings) before continuing.
2. Tap **Review encryption setup**. Mosaic checks for a free slot from KEY4 down to KEY0. The example shows KEY3. Your board may offer a different slot.
3. **Confirming permanently programs the displayed eFuse slot.** To cancel, tap **Back**. To proceed, press **Hold 3 seconds to enable** and release after three seconds. You can replace or remove the OpenAI API key later.

| Review the available slot | Confirm or go back |
| --- | --- |
| ![Protect your API key screen offering eFuse KEY3 and Review encryption setup](docs/screenshots/openai-storage.png) | ![Confirmation asks whether to permanently program KEY3 and offers Back or Hold 3 seconds to enable](docs/screenshots/openai-confirm.png) |

**Upgrading with a previously saved key?** Mosaic commits and reads back the encrypted copy before purging the active plaintext entry. Until migration succeeds, the old plaintext entry can remain in flash and Mosaic will not use it for answers. **Revoke and replace the old key** because older flash records or previous HTTP transfers may have exposed it.

### Add or replace a key

1. Create a dedicated [OpenAI project API key](https://platform.openai.com/api-keys) with access to Realtime for voice or permission to create Responses for text. Answer requests use that project's API billing.
2. Connect your phone and Mosaic to the same trusted Wi-Fi. Let Mosaic sync its clock. In **Settings → OpenAI API key**, scan the QR code **on your board** and keep that screen open. The code contains a temporary HTTPS address. The example below cannot pair a device.
3. Each session uses a new self-signed certificate, so your browser may warn you. **Before entering a key**, open the browser’s certificate details and compare the entire SHA-256 fingerprint with both lines on Mosaic. Ignore spaces, colons and letter case. If they differ or you cannot inspect the fingerprint, close the page and use **Type on device**. Never install a trusted root or profile for this setup.
4. On your phone, paste the key into **Project API key** and tap **Save key** or **Replace key**. Mosaic returns to Settings. A masked preview such as `***Demo` confirms that the key was saved.

| On Mosaic, check both fingerprint lines | After saving, check Settings |
| --- | --- |
| ![Example QR code with two SHA-256 fingerprint lines and the Type on device option](docs/screenshots/openai-qr.png) | ![Settings shows the Whisper address and the masked key preview ***Demo](docs/screenshots/openai-saved.png) |

Saving, leaving the screen, losing Wi-Fi or waiting five minutes closes setup. **Try again** generates a new link and fingerprint. **Remove key** disables OpenAI requests. Choose **Text only** to keep using Whisper. The hardware key stays in the chip. Revoke the API key in OpenAI if you lose the board.

### Use Realtime voice

1. Open **Settings → AI replies → Realtime voice**. Your saved Whisper address stays available if you switch back later.
2. On the face or dashboard, hold **AI** and speak. Mosaic checks for speech on the device before opening a secure WebSocket to OpenAI. Release to finish, or let the 15-second limit end the recording.
3. Listen to the AI-generated reply and read the captions. Swipe over the text to scroll. Tap to stop and dismiss, or hold **AI** during playback to interrupt and start another question.

![AI replies showing the two modes and Realtime voice selected](docs/screenshots/ai-replies.png)

Each question starts a new session with `gpt-realtime-2.1-mini` using the Marin voice and 24 kHz mono PCM in both directions. Mosaic sends audio while you speak, so canceling cannot retract audio already sent. If the connection fails, check Wi-Fi, clock sync, API credits and Realtime access. Voice mode never falls back to your Mac automatically.

### How Mosaic detects speech

**Keep holding AI while you pause to think.** Mosaic keeps recording locally until you release the button or reach 15 seconds. In Realtime voice mode, quick taps and recordings without detected speech stay on the ESP32-S31. The detector opens no OpenAI connection for those recordings. Text only mode uses a separate recording path.

The [Rust voice activity detector](main/voice/vad.rs) checks 20 ms of audio at a time. It averages each group of three samples to analyze the sound at 8 kHz. The [Realtime uploader](main/voice/realtime.rs) sends the original 24 kHz audio.

1. **Check for speech-like sound.** Mosaic reduces low-frequency rumble, measures the signal level against an adaptive noise threshold and counts how often the waveform crosses zero. It looks for a repeating pattern with a pitch around 80–400 Hz.
2. **Confirm speech before connecting.** At least four of the last seven frames must qualify, including the current frame. The strongest qualifying frame must be at least 20% louder in amplitude than the weakest. This helps reject clicks and steady tones. Once speech starts, the detector relaxes this rule so a sustained vowel can continue.
3. **Keep the edges of words.** Mosaic includes up to 120 ms before the first qualifying frame in the confirmed group and up to 200 ms after the last detected speech. This helps preserve quiet consonants.
4. **Hold back silence.** After those 200 ms, Mosaic keeps the remaining audio in its recording buffer. If it detects speech again, it sends the entire pause in order before the next words. If you release the button, the remaining silence stays on the device.

For example, a six-second button press might contain the following audio.

| Time | Recorded sound | Audio sent |
| --- | --- | --- |
| 0–1 s | Leading silence | Last 120 ms |
| 1–2 s | “What is” | 1 s |
| 2–3 s | Pause | Full 1 s when speech resumes |
| 3–4 s | “the capital of France?” | 1 s |
| 4–6 s | Trailing silence | First 200 ms |

With those detection boundaries, Mosaic sends **3.32 seconds of audio**, about 45% less input audio. The savings depend on how much silence surrounds your question. Trimming has no effect on the length of the spoken reply.

The detector cannot identify who is speaking. A television, music or nearby conversation can trigger it. Whispers and very quiet speech may go undetected. If you see **No speech detected**, try speaking in your normal voice closer to the microphone.

### Ask a question

In **Text only** mode, configure Whisper and add a key. Hold **AI**, ask a question and release. Your words appear with **Thinking...** while Mosaic waits for the first part of the answer. The reply replaces the question as it arrives. Swipe vertically over the text to read longer answers. Tap to dismiss.

| Waiting for an answer | Reading the reply | If the request times out |
| --- | --- | --- |
| ![The question appears above Thinking...](docs/screenshots/openai-thinking.png) | ![Mosaic displays a four-line reply beginning “What's going on?”](docs/screenshots/openai-answer.png) | ![OpenAI timed out, with the original question and a Retry answer button](docs/screenshots/openai-retry.png) |

**Retry answer** resends the same transcript without recording or contacting Whisper again. Mosaic calls OpenAI’s Responses API directly over verified HTTPS using `gpt-6.2-sol` with low reasoning effort and `store: false`.

If horizontal gaps split letters across a line, compare the display with the reply above. The [current firmware](README.md#flash-and-run) aligns screen updates on both axes. This change applies to transcripts and replies, so you can check it with transcription alone.

### What encryption covers

The OpenAI API key lives in a dedicated AES-XTS encrypted NVS partition. ESP-IDF derives the storage keys at runtime using the ESP32-S31 HMAC peripheral and a protected 256-bit eFuse secret. Mosaic records the slot number and storage location together in the default NVS partition before programming the chip. Keep that partition intact across upgrades.

The existing Wi-Fi and other settings remain in their original NVS partition. This change leaves the Mac's local Whisper audio connection unchanged. Secure Boot is disabled in the development configuration, so someone who can replace the firmware could still use the chip to decrypt the key.

### Key storage warnings

If an older build shows **Existing vault needs its key** or **eFuse KEY4 is unavailable**, run `idf.py flash` from this project and reopen **Settings → OpenAI API key**. Keep the data on the board. The old check could mistake a single leftover byte for a previous vault.

- **A matching vault is found.** Mosaic checks the encrypted namespace and checksum before opening it. If the slot record is missing, it checks protected HMAC slots without mounting the partition under a guessed key. A matching vault can reopen without programming another eFuse.
- **Keep existing data.** The first area is occupied. Mosaic offers the separate, empty `voice_spare` partition and leaves `voice_keys` untouched. Review the permanent eFuse action before confirming. If you expected to recover a specific existing key, choose **Back** and investigate first.
- **No empty key storage** or **Saved key cannot open storage.** Setup stops to preserve the data. Do not erase flash or manually program another eFuse. Keep a backup of the board before further diagnosis. Transcription remains available.

<details>
<summary>Compare the two storage warnings</summary>

| A separate area is available | Both areas contain data |
| --- | --- |
| ![Keep existing data explains that Mosaic can leave the original area untouched](docs/screenshots/openai-spare.png) | ![No empty key storage confirms that nothing was erased and recommends a backup](docs/screenshots/openai-storage-full.png) |

</details>

## Test the server independently

In a second Terminal window, run this command with a recorded WAV file and the same IP and port. A successful response contains a JSON `text` field with the words you spoke.

```sh
curl --fail -F file=@voice.wav -F response_format=json -F language=auto \
  http://192.168.1.187:8080/inference
```

The Rust firmware captures audio in [voice.rs](main/voice.rs) and handles the WAV upload and response in [whisper.rs](main/whisper.rs). Transcripts use the Montserrat font bundled with LVGL under the SIL Open Font License.
