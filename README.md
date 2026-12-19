# Mosaic

Mosaic is a touchscreen companion for the ESP-Mosaico. The screenshots show the firmware running in a 480 × 480 display simulator with sample data.

## Face and motion

Mosaic starts with a winking face that smiles, blinks, looks to one side, and occasionally looks surprised. **Double-tap** the same spot on the face to give it a coffee. It raises a steaming mug, closes its eyes for a sip, and smiles as it lowers the cup. **Tap once** to open the dashboard. Swipe **down** from the dashboard, Angle match, Heart rate, or camera preview to return directly to the face. The face also returns after 30 seconds without touch on the dashboard. Settings and Wi-Fi setup stay open until you leave them.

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

Swipe **left** at any point to open Heart rate. Swipe **right** to return to the face or dashboard where you started.

## Heart rate

Swipe **left once from Angle match** or **twice from the face or dashboard**.

Mosaic connects directly to a watch or chest strap over Bluetooth Low Energy (BLE) and displays your heart rate in beats per minute (BPM). You don’t need a phone or Wi-Fi. The sensor must advertise the [Heart Rate Service](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/HRS_v1.0/out/en/index-en.html). ANT+ alone is unsupported.

| 1. Scan for sensors | 2. Choose a sensor | 3. Read live BPM |
| --- | --- | --- |
| ![Mosaic looking for nearby heart rate sensors](docs/screenshots/heart-rate-scan.png) | ![Sensor picker listing a Garmin fēnix 8 and a Polar sensor](docs/screenshots/heart-rate-sensors.png) | ![Garmin fēnix 8 reporting 79 BPM after 42 seconds](docs/screenshots/heart-rate.png) |

1. **Start broadcasting** on your watch or wake your chest strap. Mosaic starts scanning when you open Heart rate. If the sensor is missing, bring it closer and tap **Scan again**.
2. **Tap your sensor.** If two names match, use the four hexadecimal digits below each name to tell them apart. Tap **Change** to cancel or switch sensors.
3. **Check the reading.** The timer beside **Live heart rate** starts with the first reading and advances as measurements arrive. After a reconnect, it starts again at **00:00**.

<details>
<summary>Start broadcasting on a Garmin watch</summary>

- [Forerunner 955](https://www8.garmin.com/manuals/webhelp/GUID-9D99A9D4-467A-4F1A-A0EA-023184FEA3DD/EN-AU/GUID-D8D363C2-0690-48D4-95E2-A3557E7D53C2.html) — Hold **UP**, open **Health & Wellness → Wrist Heart Rate → Broadcast Heart Rate**, then press **START**.
- [fēnix 8](https://www8.garmin.com/manuals/webhelp/GUID-EECCAC99-90D6-4AB1-9A3A-EC433D3365E2/EN-US/GUID-C9AFFA77-2E39-4079-8E55-58280EF8FE00.html) — Hold the middle-left button, open **Watch Settings → Health & Wellness → Wrist Heart Rate → Broadcast Heart Rate**, then press the upper-right button.

Check that the watch shows a live BPM. If a 955 shows dashes, wear it snugly above your wrist bone and check [**Health & Wellness → Wrist Heart Rate → Status → Auto**](https://www8.garmin.com/manuals/webhelp/GUID-9D99A9D4-467A-4F1A-A0EA-023184FEA3DD/EN-GB/GUID-AB9A0CB2-FA4B-4AD0-894B-B4B6808642A7.html).

</details>

<details>
<summary>Why does Mosaic show dashes instead of BPM?</summary>

| Check sensor contact | No recent reading |
| --- | --- |
| ![The sensor reports poor contact and Mosaic shows dashes](docs/screenshots/heart-rate-contact.png) | ![Mosaic hides the last BPM after five seconds without a measurement](docs/screenshots/heart-rate-stale.png) |
| Check the fit of the strap or watch. If you use a watch, confirm it shows a live BPM. | Mosaic has gone five seconds without a measurement. Keep the sensor nearby and broadcasting. |

The number returns automatically when the sensor sends a valid BPM. If you see **Waiting for heart rate**, Mosaic is still waiting for a measurement or the sensor has sent zero.

</details>

<details>
<summary>BLE connection timing, retries and error messages</summary>

The [BLE receiver](main/heart_rate/) stops the picker scan when you tap a sensor. The controller scans continuously for that Bluetooth address while connecting. Mosaic allows 30 seconds for setup, including up to two retries after delays of 500 ms and 1 second.

If Bluetooth times out after a live reading, Mosaic clears the BPM and automatically reconnects to the same sensor. Keep the watch broadcasting. For **Forerunner** watches, recovery starts with the original 12.5–25 ms interval range, zero peripheral latency and automatic channel selection. For other sensors, Mosaic first reuses the interval, latency and channel selection that delivered a BPM, then falls back to a range of intervals if needed. Each live timeout gets up to two reconnect attempts within a fresh 30-second window. Tapping **Change** or leaving Heart rate cancels recovery.

Mosaic uses ESP-IDF's NimBLE host to connect directly to the sensor. A connected watch can read **Mosaic** through the standard GAP Device Name characteristic (`0x2A00`). The watch decides whether to display it. Mosaic also broadcasts its name to nearby Bluetooth scanners for up to 30 seconds each time you open the picker or tap **Scan again**. Selecting a sensor or leaving the screen stops the broadcast. It contains no heart rate data and accepts no incoming connections.

**Connection timing**

| Timer | What happens when it expires |
| --- | --- |
| 10 s per connection attempt | NimBLE stops trying to open that link. |
| 5 s without progress during service discovery or subscription | Mosaic reports the stalled step and retries if time remains. |
| 30 s overall setup | The selected sensor must send its first valid measurement packet within this window, including retries. Zero and no-contact packets count. |
| 5 s since the last measurement | Mosaic hides the stale BPM and keeps listening on the same connection. |
| 6 s requested Bluetooth supervision timeout | The controller reports a lost connection if it receives no valid link packets for the negotiated interval. This timer applies even when the sensor has no new BPM to send. |

Live streaming has no duration limit. The timer advances even when consecutive measurements have the same BPM.

**Sensor requested 4000 ms • Active 6000 ms** means the watch asked for four seconds and the current link is using six. **Last drop #1** refers to the previous connection. It shows the drop count, error, time from connection to disconnect, and previous link timeout when available. After a reconnect, the line below shows the last timing event on the dropped link and how many seconds after connection it occurred. A Wi-Fi test message takes priority on that line. Choosing a sensor or starting a new scan clears this history.

For a **Forerunner**, Mosaic declines the whole timing update if the watch requests less than six seconds of supervision on the initial link or first reconnect after a Bluetooth timeout (`0x208`). This keeps the current interval and latency. If setup fails on an open link, the next attempt allows the watch's settings. Other sensors can negotiate interval and latency normally. Mosaic requests a six-second minimum for them only on the first reconnect after a shorter supervision timeout. The serial log records the controller's actual interval, latency and timeout, along with any parameter update failures.

Mosaic initially requests a 12.5–25 ms connection interval. After one `0x23E` establishment failure, it tries 30–50 ms. After two such failures it tries Channel Selection Algorithm #1 (**CSA 1**) with the original interval range. Mosaic checks Bluetooth events every 20 ms during setup and every 100 ms while streaming.

If setup fails, the screen lists the step reached on each attempt.

| Message | What happened |
| --- | --- |
| **No link • 0x23E** | The Bluetooth controller reported a failed connection attempt. The time in milliseconds runs from the start of the connection request to the failure callback. |
| **Early drop • 0x23E** | The Bluetooth host reported a disconnect before it told Mosaic the connection was ready. |
| **Service discovery • Stalled 5 s** | The link opened but discovery stopped progressing. When time and retries remain, Mosaic reconnects and checks the service list for Heart Rate. |
| **First reading** | The sensor acknowledged the request to enable heart rate notifications. Mosaic was still waiting for a measurement. |
| **Streaming • BLE 0x208** | The Bluetooth link timed out after live readings had started. Mosaic will look for the selected sensor again. If the sensor has stopped broadcasting, restart the broadcast. |
| **30 s limit** | Mosaic reached its overall setup deadline. A **BLE 0x00D** entry means the Bluetooth stack itself reported a timeout. |

On a link failure, the screen shows the Bluetooth controller's clock source and the last broadcast signal strength, if available. **Main XTAL** means the controller selected the board's main crystal.

</details>

If Mosaic is connected to Wi-Fi, tap **Retry with Wi-Fi off** after a link failure to check whether sharing the radio affects the connection. This stops the Wi-Fi driver for the test. Mosaic restarts Wi-Fi and requests reconnection when you leave, change sensors, or the test fails. Saved Wi-Fi settings stay intact.

Swipe **right** to return to Angle match or **down** for the face. Leaving Heart rate ends the connection and cancels any retries. Mosaic does not save heart rate readings.

### Check the receiver with a Mac

Use the [test sensor](tools/ble-test-sensor) to try a second BLE source without flashing Mosaic or buying a strap. Stop the watch broadcast to avoid mixing up sensors. From the Mosaic project directory on a Mac with Bluetooth enabled, run

```sh
cargo run --locked --manifest-path tools/ble-test-sensor/Cargo.toml
```

Allow Bluetooth access if macOS asks. Once the terminal says **Advertising HR Test**, tap **Scan again** on Mosaic. Select **HR Test** or the new sensor that appears. The advertised name can vary on macOS. Nearby receivers can subscribe to the synthetic readings. Press **Ctrl-C** to stop early, or let the test end automatically after three minutes.

**A receiver subscribed** in Terminal confirms that a receiver enabled notifications. **Queued** means macOS accepted a reading for transmission. Check the Mosaic display to confirm delivery.

- **72 and 96 BPM alternate every five seconds** — Mosaic connected, found the Heart Rate service, and received notifications from the Mac. Compare this with the watch on the same firmware and Wi-Fi setting.
- **Early drop on both devices** — the failure occurs before service discovery with two different broadcasters. Record the error code, attempt times, clock source, and Wi-Fi state.
- **No test sensor appears** — check that advertising started and the Mac has Bluetooth permission. No connection attempt has been tested yet.

## Camera and gallery

Swipe **right** on the face or weather dashboard to open a full-screen live camera preview. Mosaic checks for the camera module in the **left expansion slot (H2)** each time. If the module is unavailable, the screen explains why. Swipe **left** to close the preview and return to where you started. Power off the board before attaching or removing the camera.

| Camera preview with a test pattern | The same frame in the gallery |
| --- | --- |
| ![Camera preview with Gallery and Capture buttons below the color bars](docs/screenshots/camera.png) | ![Gallery showing Photo 2 of 2 with Camera and Older buttons](docs/screenshots/gallery.png) |

Tap **Capture** to save what you see in the preview as a 480 × 480 JPEG on the board. **Saved photo** confirms the write. Photos survive a restart and work offline. If the NAND storage needs setup, Mosaic offers **Set up** and then **Erase NAND**. Confirming erases every file on that chip. Choose **Cancel** to keep its contents.

Tap **Gallery** on the camera screen to see the newest photo, even with the camera module detached. Swipe left for older photos or right for newer ones, or use **Older** and **Newer**. Tap **Camera** to resume the preview or swipe down to return to the face. If the preview fails to start, tap **Retry** to try again. Files are numbered in `/nand/mosaic-photos/` and storage capacity depends on their compressed sizes.

## Voice transcription and OpenAI answers

Choose **Settings → AI replies**. Mosaic remembers your choice after restart. From the face or weather dashboard, **hold AI** to speak for up to 15 seconds and release for a reply.

| Text only (default) | Realtime voice |
| --- | --- |
| [Whisper on your Mac](WHISPER_SERVER.md) transcribes the recording. With an OpenAI key, Mosaic sends the transcript for a written answer. Without a key, you see the transcript. | Mosaic streams microphone audio directly to OpenAI and plays the AI-generated reply with captions. Requires Wi-Fi and an OpenAI API key. Works without a Mac. |
| ![Settings showing AI replies set to Text only](docs/screenshots/settings.png) | ![AI replies with Realtime voice selected](docs/screenshots/ai-replies.png) |

In **Realtime voice**, Mosaic [detects speech on the device](WHISPER_SERVER.md#how-mosaic-detects-speech) before connecting to OpenAI. Keep holding **AI** through pauses. Release to finish your question.

Hold **AI** during playback to interrupt and ask another question. Tap to stop or dismiss. Each question starts a new conversation. Audio already sent to OpenAI cannot be recalled.

Open **Settings → AI usage** for estimated USD cost, question count and average cost per question for today and the current calendar month. Mosaic uses the dashboard clock and saves totals across restarts. Tracking begins with this firmware and covers only this device.

Each voice or text request with a final OpenAI usage report counts once, including retries. Local Whisper transcription is excluded. Interrupted replies may be missing if the connection closes before the report arrives. Estimates use the [standard token prices](https://developers.openai.com/api/docs/pricing) stored in [usage.rs](main/usage.rs). Check your OpenAI account for actual charges.

In **Text only**, enter the Mac’s address in **Settings → Transcription server**. Mosaic sends the recording to Whisper when you release AI.

| Hold AI to speak | Transcript from Whisper | Optional OpenAI reply |
| --- | --- | --- |
| ![Listening face with five bars showing the microphone level](docs/screenshots/listening.png) | ![Mosaic shows the transcript “Could you give me some advice?”](docs/screenshots/transcript.png) | ![Four lines of an answer beneath the smiling face, beginning “What's going on? Tell me a little about the situation”](docs/screenshots/openai-answer.png) |

The written answer replaces the transcript as it streams in. **Swipe the text** to read more, **tap** to dismiss, or use **Retry answer** to resend the same question without recording again.

To enable answers, open **Settings → OpenAI API key** and follow the [illustrated setup guide](WHISPER_SERVER.md#5-enable-openai-answers-on-mosaic). First-time setup permanently dedicates one eFuse slot to encryption if you confirm. Before pasting a key on your phone, compare the certificate fingerprint with the one on Mosaic. If you can’t verify it, choose **Type on device**. Both modes use API credits for OpenAI answers. If you remove the key, choose **Text only** for Whisper transcription.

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
| ![Settings with Wi-Fi, Transcription server, OpenAI API key, AI replies, Calendar, and Nearby planes](docs/screenshots/settings.png) | ![Wi-Fi picker connected to Mosaic Lab with password-protected and open networks listed](docs/screenshots/wifi.png) |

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

Heart rate uses NimBLE. [sdkconfig.defaults](sdkconfig.defaults) enables the central, observer and broadcaster roles and the read-only GAP name. The GATT server answers the watch's name requests while Mosaic receives measurements as a GATT client. Bluetooth runs on core 1. Mosaic handles reconnection.

If you have an older local `sdkconfig` with a different Bluetooth host, use `idf.py menuconfig` to select NimBLE and apply the Bluetooth settings from [sdkconfig.defaults](sdkconfig.defaults). Run `idf.py build` in the project root. On a board already using the 4 MiB Mosaic partition layout, run `idf.py app-flash` to update just the application.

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
