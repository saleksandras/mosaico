# Mosaic project memory

Mosaic uses custom instructions, capabilities, and data to tailor ChatGPT to the project.

## Implementation language

All agents working on Mosaic must use Rust as the primary implementation language. Propose a non-Rust solution only when a specific technical constraint requires it. Explain the constraint, describe which part needs the alternative, and wait for the user's explicit approval before implementing that part.

## ESP-Mosaico hardware

ESP-Mosaico is an expandable smart interaction development kit based on the Espressif ESP32-S31. It targets magnetic expansion toys, motion sensing, square touch display HMI, and edge voice and multimedia applications.

- **Radio and memory.** The ESP32-S31NRV16 supports 2.4 GHz Wi-Fi 6 (IEEE 802.11b/g/n/ax), Bluetooth 5.4 (LE + BR/EDR), and IEEE 802.15.4 (Thread / Zigbee). It has 16 MB of in-package PSRAM. The board adds 16 MB of SPI NOR flash for programs and data and 1 Gbit (128 MB) of SPI NAND flash for graphics, multimedia, and asset caching.
- **Display, audio, and motion.** The 2.16-inch, 480 × 480 square touch display uses QSPI, a CO5300 display driver, and a CST9220-series touch controller. The board pairs an ES8311 mono audio codec with an NS4150B speaker amplifier. Motion and magnetic sensing use a BMI270 6-axis IMU and two BMM150 magnetometers.
- **Power and interfaces.** The board accepts USB Type-C 5 V or a 3.7 V / 65 mAh Li-ion battery. Both the Type-C port and the left and right module interfaces support power input and output. The USB 2.0 High-Speed OTG port supports power, debugging, and communication. The board reserves UART expansion capability and exposes GPIOs and power through two 2 × 10-pin, 2.54 mm pitch module headers.

### Front PCB component map

Numbers follow the supplied clockwise order. Left and right refer to the front PCB figure.

#### CoreBoard

The CoreBoard integrates the SoC, RF antenna, power management, display connector, audio codec, and sensors.

| No. | Component | Description |
| --- | --- | --- |
| 1 | ESP32-S31NRV16 | Dual-core 32-bit RISC-V SoC running at up to 320 MHz, with 16 MB of in-package PSRAM and the radios listed above. |
| 2 | KH-3216-A35 ceramic antenna | 2.4 GHz ceramic chip antenna for Wi-Fi and Bluetooth. |
| 3 | TLV62569 | Buck converter supplying the system 3.3 V rail for the display. |
| 4 | BMM150 #2 | 3-axis magnetometer at I²C address `0x11`. |
| 5 | SY7088 | Boost converter for rails above battery voltage. |
| 6 | Display connector | Connects the 2.16-inch, 480 × 480 QSPI display with CO5300 driver and CST9220 touch controller. |
| 7 | TP4057 | Charger for the onboard Li-ion battery. |
| 8 | BQ27220 | Fuel gauge at I²C address `0x55`. Reports voltage, current, state of charge, and related status. |
| 9 | HUSB320 | USB Type-C controller for configuration channel (CC) detection and USB power direction. |
| 10 | Charge LED | Orange while charging and white when fully charged. |
| 11 | SAM8108 | Power on/off controller operated by the POWER button. |
| 12 | HE9073A33 | Dedicated low-dropout regulator for the audio codec to reduce noise. |
| 13 | NS4150B | Low-EMI, filterless 3 W mono Class-D speaker amplifier. |
| 14 | ES8311 | Low-power mono audio codec at I²C address `0x19`, connected to the SoC over I²S. |
| 15 | BMM150 #3 | 3-axis magnetometer at I²C address `0x12`. |
| 16 | BMI270 | 6-axis IMU combining an accelerometer and gyroscope at I²C address `0x69`. |
| 17 | GD25Q128EWIGR | 16 MB (128 Mbit) SPI NOR flash for programs and data. |
| 18 | GD5F1GM7UEYIGR | 1 Gbit (128 MB) SPI NAND flash for asset storage. |

#### BaseBoard

The BaseBoard carries the speaker, battery, external 3.3 V buck converter, and both module headers. A board-to-board connector mates it to the CoreBoard.

| No. | Component | Description |
| --- | --- | --- |
| 19 | Speaker | Onboard speaker driven by the NS4150B amplifier. |
| 20 | BTB connector | 60-pin, 0.5 mm pitch board-to-board connector linking the CoreBoard and BaseBoard. |
| 21 | Right expansion header | 2 × 10-pin dual-row header, 2.54 mm pitch, exposing GPIOs and power. |
| 22 | Battery | 3.7 V / 65 mAh Li-ion battery for portable power. |
| 23 | TLV62569 | Buck converter supplying the external 3.3 V rail, isolated from the internal MCU supply. |
| 24 | Left expansion header | 2 × 10-pin dual-row header, 2.54 mm pitch, exposing the remaining GPIOs and power. |
