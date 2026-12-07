# Mosaic

Mosaic is a touchscreen companion for the ESP-Mosaico. The screenshots show the firmware running in a 480 × 480 display simulator with sample data.

## Face and motion

Mosaic starts with a winking face that smiles, blinks, looks to one side, and occasionally looks surprised. **Double-tap** the same spot on the face to give it a coffee. It raises a steaming mug, closes its eyes for a sip, and smiles as it lowers the cup. **Tap once** to open the dashboard. Swipe **down** from the dashboard, Angle match, Breathing, or camera preview to return directly to the face. The face also returns after 30 seconds without touch on the dashboard. Settings and Wi-Fi setup stay open until you leave them.

| On startup | Double-tap for coffee | Shake for dizzy eyes |
| --- | --- | --- |
| ![Mosaic winking under its beanie and glasses](docs/screenshots/face.png) | ![Mosaic closing its eyes to sip from a steaming mug](docs/screenshots/coffee.png) | ![Mosaic with spinning eyes and a downturned mouth](docs/screenshots/shake.png) |

While the face is showing, the BMI270 accelerometer lets you interact with it in three ways.

- **Tilt to move the eyes.** Hold the screen facing you and lower one side as if turning a steering wheel. The eyes shift sideways as you tilt and return to their usual position when the edges are level again.
- **Shake for a dizzy face.** Give Mosaic a quick back-and-forth shake. Its eyes spin and its mouth turns down for about 2.4 seconds after the last shake.
- **Pick it up for a grin.** Leave Mosaic flat and still on a table for at least 1.2 seconds, then lift it. The eyes widen and the face grins. A very slow, level lift can go unnoticed because Mosaic detects pickup from changes in acceleration or tilt.

## Angle match

Swipe **left once** from the face or weather dashboard to play. The game uses the BMI270 accelerometer to measure your tilt. Hold Mosaic upright with the screen facing you and turn it like a steering wheel. Lower the right edge for a positive angle or the left edge for a negative one.

Line up the blue horizon with the two dots. It turns orange when you reach the target. Hold within **2° for one second** to advance. The three targets are **40°**, **−25°**, and **15°**. After the last one, tap to play again.

![Angle match showing a live tilt of 15° and two dots marking the 40° target](docs/screenshots/angle-match.png)

Swipe **left** at any point to open Breathing. Swipe **right** to return to the face or dashboard where you started.

## Breathing

Swipe **left twice** from the face or weather dashboard to open **Breathing**. While seated, secure Mosaic against your lower ribs with the screen facing outward. A comfortable elastic strap keeps your hands free. Tap the screen and let the board settle quietly. Start with an inhale when Mosaic says **“Inhaling.”** Follow the spoken **“Inhaling”** and **“Exhaling”** cues for **three comfortable breaths**. The face shows the timing and the screen counts the breaths. A short tone signals that calibration is complete.

Breathe at your own pace after the tone. Mosaic learns the direction your chest tilts across all three accelerometer axes. The **Motion** value rises as you inhale and falls as you exhale. The face expands and relaxes with the measured movement. The turn threshold depends on the noise during settling and the typical size of your calibration breaths. The speaker announces each detected change of phase. When movement levels off, the screen shows **No clear movement** and the speaker falls silent.

| Inhaling | Exhaling |
| --- | --- |
| ![Breathing face expanded with a motion reading of 14 mg](docs/screenshots/inhale.png) | ![Breathing face relaxed with a motion reading of 2 mg](docs/screenshots/exhale.png) |

If calibration stops, Mosaic tells you whether it saw too little movement, an unclear exhale, or a change of direction. Tap to recalibrate after shifting in your chair or moving the board. Breathing and its audio cues work offline. Swipe **right** to return to Angle match or **down** to return to the face.

### Check detection against your own breaths

1. Tap **Record with laptop** and scan the QR code with a phone on the same Wi-Fi as Mosaic. Open the page on the phone or share the link to your laptop on the same network. Secure Mosaic against your lower ribs and choose **Start calibration** on the webpage. The QR code closes and Mosaic guides you through three breaths. If you already started on the board, the page opens at your current step.
2. Follow the cues on the page or listen to Mosaic. After calibration, **Inhale**, **Exhale**, and **Pause** appear together. Tap what you feel as it starts. The page confirms each saved mark. On a laptop, choose **Use Enter to alternate breaths** to mark each turn with the Enter key. The **Live readings** panel updates once per second with raw X/Y/Z acceleration in g, an eight-second chart of axis changes while recording, and the signed **Motion** value in mg once calibrated. Use **Restart calibration** to retry while keeping the samples already recorded.
3. Choose **Finish session** to see matched turns, missed turns, extra announcements, and mean timing difference. **Download CSV** saves the timestamped raw X/Y/Z readings in g, detected phases, and reference marks. Recording stops after two minutes including calibration. Download before leaving Breathing or before the five-minute pairing link expires.
4. To discard a recording, choose **Start over → Clear recording**. Samples, marks, results, and calibration are cleared together. The same link stays open for another five minutes. Choose **Start calibration** when you are ready for a fresh recording.

The comparison starts at your first mark. Each mark can match one announcement from 350 ms before the mark to two seconds after it, within the marked phase. Positive delay means Mosaic detected the turn after your mark. The board timestamps marks when they arrive over Wi-Fi, so the timing includes your reaction and network delay.

## Camera and gallery

Swipe **right** on the face or weather dashboard to open a full-screen live camera preview. Mosaic checks for the camera module in the **left expansion slot (H2)** each time. If the module is unavailable, the screen explains why. Swipe **left** to close the preview and return to where you started. Power off the board before attaching or removing the camera.

| Camera preview with a test pattern | The same frame in the gallery |
| --- | --- |
| ![Camera preview with Gallery and Capture buttons below the color bars](docs/screenshots/camera.png) | ![Gallery showing Photo 2 of 2 with Camera and Older buttons](docs/screenshots/gallery.png) |

Tap **Capture** to save what you see in the preview as a 480 × 480 JPEG on the board. **Saved photo** confirms the write. Photos survive a restart and work offline. If the NAND storage needs setup, Mosaic offers **Set up** and then **Erase NAND**. Confirming erases every file on that chip. Choose **Cancel** to keep its contents.

Tap **Gallery** on the camera screen to see the newest photo, even with the camera module detached. Swipe left for older photos or right for newer ones, or use **Older** and **Newer**. Tap **Camera** to resume the preview or swipe down to return to the face. If the preview fails to start, tap **Retry** to try again. Files are numbered in `/nand/mosaic-photos/` and storage capacity depends on their compressed sizes.

## Voice transcription and OpenAI answers

First, [set up Whisper on your Mac](WHISPER_SERVER.md) and enter its address in **Settings → Transcription server**. You can dictate without an OpenAI key.

From the face or weather dashboard, **hold AI** and speak. The bars move with your voice. Release the button to send the recording to Whisper on your Mac. A quick tap shows the listening face without sending audio.

| Hold AI to speak | Transcript from Whisper | Optional OpenAI reply |
| --- | --- | --- |
| ![Listening face with five bars showing the microphone level](docs/screenshots/listening.png) | ![Mosaic shows the transcript “Could you give me some advice?”](docs/screenshots/transcript.png) | ![Four lines of an answer beneath the smiling face, beginning “What's going on? Tell me a little about the situation”](docs/screenshots/openai-answer.png) |

With a key saved, Mosaic sends the transcript directly to OpenAI over HTTPS using your API credits. The reply replaces the transcript as it streams in. **Swipe the text** to read more, **tap** to dismiss, or use **Retry answer** to resend the same question without recording again.

To enable answers, open **Settings → OpenAI API key** and follow the [illustrated setup guide](WHISPER_SERVER.md#5-enable-openai-answers-on-mosaic). First-time setup permanently dedicates one eFuse slot to encryption if you confirm. Before pasting a key on your phone, compare the certificate fingerprint with the one on Mosaic. If you can’t verify it, choose **Type on device**. **Remove key** returns Mosaic to transcription only.

## Clock, weather, and calendar

The dashboard shows the weekday, date, and a 24-hour clock. Mosaic syncs the clock over Wi-Fi and keeps time through a disconnect. After a cold start, it displays dashes until the first time sync. The board plays a 250 ms, 600 Hz tone once at startup.

Connect a Google calendar in **Settings → Calendar** to see your current or next event beneath the clock. Tap the event row to open **Today**, a combined agenda for your connected calendars. [Set up Google Calendar on Mosaic](GOOGLE_CALENDAR.md).

| Clock and weather | Tap the event for today's agenda | Five-minute reminder |
| --- | --- | --- |
| ![Dashboard at 09:25 showing a 09:30 standup and partly cloudy weather in Vilnius](docs/screenshots/dashboard.png) | ![Today lists Standup, Design review, and Lunch walk with their start times](docs/screenshots/calendar.png) | ![Mosaic's face showing “Standup in 5 min”](docs/screenshots/meeting-reminder.png) |

Five minutes before a timed event, the face lowers its coffee and shows a countdown such as **Standup in 5 min**. Tap the face to see the meeting title and its start time in Vilnius. Tap again to return. The reminder can appear on the face or bring it up from the clock. While you use another screen or the microphone, it waits until you return and the event is still upcoming.

When online, Mosaic fetches the outdoor temperature in °C, a condition icon, and today's high and low from [Open-Meteo](https://open-meteo.com/). It refreshes every 15 minutes. Disconnecting hides the entire weather panel and shows a crossed Wi-Fi icon in the top-right corner. The forecast and clock default to Vilnius, Lithuania. To use another location, change the city label, forecast coordinates and time zone, and clock time-zone rule in `main/weather.rs`.

## Nearby planes

Connect Mosaic to Wi-Fi and open **Settings → Nearby planes → Set location and radius**. Scan the QR code from a phone on the same Wi-Fi. Enter the device’s latitude and longitude in decimal degrees and a radius from 1 to 25 km (default 5 km). **Preview bounds** shows the four OpenSky parameters for those coordinates without saving or calling OpenSky. Tap **Save settings**, then **Enable checks** on Mosaic. The board keeps your coordinates, radius, and enabled setting across restarts and upgrades.

For example, central Vilnius at **54.6872, 25.2797** with a **5 km** radius produces the following search rectangle.

| `lamin` (south) | `lomin` (west) | `lamax` (north) | `lomax` (east) |
| ---: | ---: | ---: | ---: |
| 54.6422 | 25.2019 | 54.7322 | 25.3575 |

Mosaic checks the actual horizontal distance before showing an airborne aircraft. The face shows its callsign (or ICAO24 address), distance and, when available, the route as airport codes such as `VNO to RIX`. Tap the face to see **From** and **To**, with place names when the display font supports them, plus aircraft category and altitude. Multiple matches rotate every four seconds. The weather panel returns when the area clears, all positions expire after 40 seconds, or the OpenSky request fails. [OpenSky state vector fields](https://openskynetwork.github.io/opensky-api/rest.html#all-state-vectors)

| Nearby flight on the face | Tap for route and altitude |
| --- | --- |
| ![Flight BTI123 shown 3.2 km away on the VNO to RIX route](docs/screenshots/plane-alert.png) | ![Flight details showing Vilnius to Riga and an altitude of 920 m](docs/screenshots/nearby-plane.png) |

Mosaic looks up a nearby flight’s callsign in adsbdb in the background. The airports are the published route for that callsign and can differ from the actual flight, for example during a diversion. Flights without a match show **Route unavailable**. The device caches successful lookups for six hours and unknown callsigns for one hour. [adsbdb callsign API](https://www.adsbdb.com/)

Mosaic plays a short chime the first time it detects each nearby flight. It remembers the aircraft address and callsign for 18 hours after the last sighting, including gaps in coverage. When a callsign is missing, Mosaic uses the aircraft address. The 128 most recently seen alerted flights are remembered across restarts.

Checks start immediately when enabled and online, then run every **120 seconds** when quiet and **30 seconds** after a nearby detection. Mosaic uses anonymous OpenSky access. The quota is **400 credits per day per IP**, and a small rectangle costs one credit per request. At two-minute intervals, 400 checks cover roughly **13 hours 20 minutes**. Nearby traffic or other devices sharing the IP can use the quota sooner. Mosaic pauses on a rate limit and retries after the delay OpenSky returns. [OpenSky API credits](https://openskynetwork.github.io/opensky-api/rest.html#api-credits)

## Wi-Fi

Swipe up from Home to open **Settings**. Tap **Wi-Fi** to scan nearby networks. The connected network appears first with a checkmark. Tap a network to join and enter its password if prompted. **Rescan** refreshes the list. **Back** closes the password form or returns to Settings. Swipe down from Settings to return home.

| Swipe up for Settings | Tap Wi-Fi to choose a network |
| --- | --- |
| ![Settings with Wi-Fi, Transcription server, OpenAI API key, Calendar, and Nearby planes](docs/screenshots/settings.png) | ![Wi-Fi picker connected to Mosaic Lab with password-protected and open networks listed](docs/screenshots/wifi.png) |

Mosaic remembers the last network that gave it an IP address and tries to reconnect in the background at startup. If that network is out of range, open **Settings → Wi-Fi** to choose another. A failed connection keeps your previously saved network.

The dashboard layout and refresh logic are in `main/dashboard.rs`, the forecast parser is in `main/weather.rs`, and the boot tone is in `main/demo.rs`. C adapters connect Rust to LVGL and ESP-IDF's network, display, and speaker APIs. The large numerals use a subset of Inter Light under the [SIL Open Font License](main/fonts/OFL.txt).

## Build on macOS

### One-time setup

With Homebrew and a Rust 2024-compatible toolchain installed, add the Rust target and install ESP-IDF. The installer names this SDK environment `mosaic`.

```sh
rustup target add riscv32imafc-unknown-none-elf
brew install espressif/eim/eim
eim install -i 2b10d1278a547f5dc92efbe516144b4ae85f80cb --version-name mosaic
```

The value after `-i` is the Git commit ID of a specific revision on Espressif’s `release/v6.2` branch. Pinning that revision means everyone following these instructions installs the same ESP-IDF source code even as the branch changes.


to activate the environment, run the following command in your terminal:
`source ~/.espressif/tools/activate_idf_mosaic.sh`



### Activate and build

Open a terminal in the directory containing this README. Activate the SDK in each new terminal so the shell can find `idf.py`.

```sh
eim shell mosaic
```

Inside that shell, check the SDK version, select the board target, and build. The first build downloads the pinned board support package and dependencies, including the Rust crates in `main/Cargo.lock`.

```sh
idf.py --version
idf.py --preview set-target esp32s31
idf.py build
```

For subsequent builds in the same shell, run `idf.py build`.

The camera uses GPIO33, which the USB Serial/JTAG console also uses. New builds use UART for logs. If you are upgrading an existing `sdkconfig` with USB Serial/JTAG enabled, use `idf.py menuconfig` to select UART as the primary console, set the secondary console to None, and disable USB Serial/JTAG. USB bootloader flashing remains available.

During configuration, the pinned camera component applies Espressif’s frame-capture patch to the ESP-IDF checkout and a timing patch to the managed SC101IOT sensor driver. Use the project’s `mosaic` SDK environment for this build.

### Firmware partition size

Mosaic has 16 MiB of program flash. The Wi-Fi picker build left only 3% free in ESP-IDF’s 1,500 KiB factory app partition. [partitions.csv](partitions.csv) expands that partition to 4 MiB at the same address (`0x10000`), giving the same firmware 2.57 MiB of headroom (64%). [sdkconfig.defaults](sdkconfig.defaults) selects this layout for new builds.

Run `idf.py build` and look for `Smallest app partition is 0x400000 bytes`. If you see that value, the 4 MiB layout is already active. To resize it later, edit the `Size` column of the `factory` row in `partitions.csv`, rebuild, and flash.

### Configure the project with menuconfig

Run this command from the project root in the activated SDK shell to open the interactive configuration menu.

```sh
idf.py menuconfig
```

If your build still reports the old partition size (`0x177000`), use these steps to switch to the project layout.

1. Open **Partition Table → Partition Table** and select **Custom partition table CSV**.
2. Return to **Partition Table**, open **Custom partition CSV file**, and enter `partitions.csv`.
3. Save and exit. Run `idf.py build` to verify the size, then `idf.py flash` to install the partition table and firmware together.

Menu changes are saved in the local `sdkconfig`. To share a setting with new checkouts, add its `CONFIG_...` value to `sdkconfig.defaults`.

| Menu option | When to use it |
| --- | --- |
| **Component config → Log → Log Level → Default log verbosity** | Choose **Debug** when troubleshooting Wi-Fi and read the output with `idf.py monitor`. |
| **Component config → LVGL configuration → Font Usage** | Enable the font sizes used by the display or choose a default font for widgets. |
| **Serial flasher config → Flash size** | Check that the build targets Mosaic’s 16 MiB flash. The CSV controls how much of it the app can use. |

## Flash and run

Connect the ESP-Mosaico using a USB-C data cable. With only this ESP board connected, run the following command in the activated SDK shell. ESP-IDF detects the port and flashes the demo over the current application.

```sh
idf.py flash
```

Use this full flash command when upgrading so ESP-IDF writes both the partition table and the firmware. The original NVS and PHY data keep their addresses and sizes. The OpenAI key uses a 24 KiB encrypted NVS partition at `0x410000` (`voice_keys`) or, when that space is occupied, a second 24 KiB area at `0xFFA000` (`voice_spare`). New setup requires an empty area. Flashing this build does not program any eFuse. [Recover from a key storage warning](WHISPER_SERVER.md#key-storage-warnings) without erasing flash.

If ESP-IDF cannot find the board, run `ls /dev/cu.*` with the board disconnected to see the existing ports. Power the board off, reconnect it by USB, and hold BOOT while powering it on. Release BOOT.

Run `ls /dev/cu.*`. A new port should appear. If the list stays the same, try another data cable or USB port.

`/dev/cu.usbmodemXXXX` is a placeholder. If you use the `-p` option, supply the exact port name that appeared in the list. You can also retry `idf.py flash` to detect the port automatically.

After flashing, restart normally with BOOT released. [ESP-Mosaico hardware guides](https://docs.espressif.com/projects/esp-dev-kits/en/latest/esp32s31/esp-mosaico/index.html)

## Ideas

- **Outdoor location with a nearby iPhone.** With the user’s permission, a companion app could get the iPhone’s coordinates through Core Location and send them to the ESP-Mosaico over Bluetooth Low Energy. The board could then display the phone’s latitude and longitude even when Wi-Fi is unavailable.
