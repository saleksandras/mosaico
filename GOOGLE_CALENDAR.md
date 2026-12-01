# Set up Google Calendar on Mosaic

Mosaic can show today’s events from up to four Google calendars on its dashboard. You need the calendar-enabled firmware and a phone or computer for setup. After pairing, Mosaic refreshes directly from Google over Wi-Fi.

## Get the calendar’s iCal link

1. Open Google Calendar in a desktop browser. If you’re already in **Settings**, scroll down the left sidebar to **Settings for my calendars** and click the calendar’s **name**. From the main calendar view, you can also hover over its name under **My calendars** and choose **⋮ → Settings and sharing**.
2. On that calendar’s settings page, scroll down to **Integrate calendar**. You can also use your browser’s Find command (⌘F on Mac or Ctrl+F on Windows) and search for `iCal`.
3. For a private calendar, copy **Secret address in iCal format**. Anyone with this link can read its events. For a calendar already shared publicly, copy **Public address in iCal format**. Google displays a public address even if the calendar’s sharing settings prevent others from reading it. [Google’s public calendar instructions](https://support.google.com/calendar/answer/37083?hl=en)

If the secret address is missing from a work or school calendar, your Google Workspace administrator may have disabled it. [Google’s calendar sync instructions](https://support.google.com/calendar/answer/37648?hl=en)

## Connect the board

1. Tap the face to open the dashboard. Swipe up to **Settings → Wi-Fi**, join your network, and wait for the clock to show the time.
2. On Mosaic, open **Settings → Calendar → Add calendar**. Use a trusted Wi-Fi network for this step. The setup form sends the private link to the board over local HTTP. Subsequent downloads from Google use HTTPS.
3. Open the address displayed on Mosaic in your computer’s browser, or scan the QR code with a phone on the same Wi-Fi. Keep the **Add calendar** screen open. The address expires after five minutes.
4. Enter a short name such as **Personal**, paste the iCal address, and press **Add calendar** in the browser. Mosaic checks the feed before saving it. When the browser confirms the connection, the board shows the calendar name and **Connected**.
5. To include another calendar, repeat these steps with its own iCal link. To disconnect one, open **Settings → Calendar** and tap **Remove** beside its name. This removes the saved link and its events from Mosaic. Your Google Calendar events stay in place.

## Read today’s agenda

Return to the clock dashboard. The row beneath the clock shows the current or next timed event. When only all-day events remain, it shows an all-day title. Tap the row to open **Today**. All-day events appear first, followed by timed events in Vilnius time. Each entry shows its calendar name. Scroll for later events and tap **Back** to return to the clock.

Mosaic fetches the latest events when you open **Today** while online. It also refreshes every 15 minutes, on Wi-Fi reconnection, and when the local date changes. If Wi-Fi drops, **Today** keeps the last successful results for the current day and marks them offline. Calendar connections survive a restart. Event titles are fetched again after the clock syncs.

## Troubleshooting

| What you see | What to do |
| --- | --- |
| **No events today**, but Google shows meetings | Tap the calendar row beneath the clock. The empty agenda shows the Vilnius date and the calendar names from the feeds when available. Open a missing event in Google Calendar and check which calendar it belongs to. If that calendar is missing from Mosaic, add its own iCal link in **Settings → Calendar**. A feed that includes only busy time slots shows those slots as **Busy**. |
| The setup address doesn’t open | Check that both devices use the same Wi-Fi and that the network allows devices to reach each other. Open **Add calendar** again for a fresh address and copy the full URL, including its port and final code. |
| The browser rejects the link | Copy the full address ending in `/basic.ics` from **Integrate calendar**. Mosaic accepts both the secret and public iCal fields. |
| **Could not download this public feed** | Open the public iCal URL in a private browser window while signed out. If you cannot download it there, use the calendar’s secret iCal address for Mosaic. You can keep your existing sharing settings. |
| **Could not read feed** or **Refresh failed** | Check the board’s internet connection and whether the secret link has been reset. Mosaic accepts feeds up to 2 MiB each and retries failed refreshes after one minute while online. |
| **Some entries unsupported** | Mosaic handles daily, weekly, monthly, and yearly repeats, including moved and cancelled instances. Some imported calendars use other recurrence rules or omit time-zone definitions. Open Google Calendar to see those entries. |

If a secret link has been exposed, use **Reset** beside the secret address in Google Calendar. Remove the old calendar connection from Mosaic and add the new address. Other apps using the old link also need the replacement. [Google Calendar Help](https://support.google.com/calendar/answer/37648?hl=en)
