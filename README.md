# Hello, Mosaic!

On boot, the ESP-Mosaico displays a centered black greeting on a white background and plays a 250 ms, 600 Hz tone once. Reset the board to hear it again.

The greeting, waveform, duration, and playback sequence are in `main/demo.rs`. The C adapter in `main/board.c` connects Rust to LVGL and Espressif’s display and speaker drivers. The build fetches a pinned version of the board support package, which selects the pin mapping for the CoreBoard revision.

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

Inside that shell, check the SDK version, select the board target, and build. The first build downloads the board support package and its dependencies.

```sh
idf.py --version
idf.py --preview set-target esp32s31
idf.py build
```

For subsequent builds in the same shell, run `idf.py build`.

## Flash and run

Connect the ESP-Mosaico using a USB-C data cable. With only this ESP board connected, run the following command in the activated SDK shell. ESP-IDF detects the port and flashes the demo over the current application.

```sh
idf.py flash
```

If ESP-IDF cannot find the board, run `ls /dev/cu.*` with the board disconnected to see the existing ports. Power the board off, reconnect it by USB, and hold BOOT while powering it on. Release BOOT.

Run `ls /dev/cu.*`. A new port should appear. If the list stays the same, try another data cable or USB port.

`/dev/cu.usbmodemXXXX` is a placeholder. If you use the `-p` option, supply the exact port name that appeared in the list. You can also retry `idf.py flash` to detect the port automatically.

After flashing, restart normally with BOOT released. [ESP-Mosaico hardware guides](https://docs.espressif.com/projects/esp-dev-kits/en/latest/esp32s31/esp-mosaico/index.html)
