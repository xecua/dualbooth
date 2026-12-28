# dualbooth

English | [日本語](README.ja.md)

A TUI application that lets a Windows/Linux dual-boot machine use the same Bluetooth devices in both systems without pairing them again. It reads the pairing keys stored by Windows and writes them to the Linux (BlueZ) settings, one device at a time, as you choose them from a list.

- Classic and BLE devices are supported. BLE support is experimental.
- Nothing is written to Windows.
- After writing, the app also makes the first connection to the device. Turn the device on and follow the instructions on the screen.
- When an existing pairing is replaced, the old settings are backed up and the command to undo the change is shown.

## Requirements

- Linux with BlueZ (the files follow the format of BlueZ 5.87)
- One of `pkexec`, `run0`, `sudo` or `doas`
- systemd (`systemctl` and `busctl`) for restarting the service and reconnecting automatically. Without it, restart the bluetooth service yourself after writing. If `busctl` is not available either, make the first connection from the Bluetooth settings of your desktop.

## Build and run

```sh
cargo build --workspace
target/debug/dualbooth-tui
```

The app starts with a dialog for choosing where to read the pairing keys from: the C drive, a SYSTEM hive file or a .reg file. Press `?` for the steps of each method. Once the keys are read, the main screen shows the list of devices on the left and the details of the focused device on the right.

| Key | Action |
| --- | --- |
| ↑ ↓, `j` / `k` | Choose a device or an option. Scroll in dialogs that show text |
| ← →, `h` / `l` | Choose a button |
| Home / End, `g` / `G` | Go to the top or bottom |
| PgUp / PgDn, Ctrl+u / Ctrl+d | Scroll the details or text by half a page |
| Enter | Open the confirmation for the focused device, or its result if this app has already processed it. In a dialog, accept the current choice |
| `o` | Choose another source |
| `?` | Show how to get the pairing keys |
| Esc | Close the front dialog |
| `q` | Quit |

The main keys are always shown at the bottom of the screen. In the path input field, letter keys type text. Press ↓ to move from the options to the input field, and ↑ to move back. To quit from there, press Ctrl+C.

Devices are processed one at a time. If you choose [Write and restart] in the confirmation, the app writes the settings, restarts the bluetooth service and makes the first connection, all in one dialog. Administrator authentication is required every time, and each restart temporarily disconnects all Bluetooth devices. A device written with [Write only] is connected after the next restart.

The app keeps trying to make the first connection even if you close the dialog. The list shows the progress, and Enter takes you back to the dialog. Writing another device in the meantime stops the attempt. You can connect the stopped device later with [Connect again] in its result, without writing it again.

Results and the commands to restore the old settings stay available until you quit the app, even if you read from another location.

Write only devices that work in Windows now. If you replace a device that you later paired again in Linux, it may stop working.

Windows does not always show a smartphone as "Connected". That alone does not mean that the pairing is no longer valid. Check whether it actually works, for example by sending a file from Windows to the phone. If it does, you do not need to pair it again.

The app itself runs as a regular user, and the first connection does not need administrator rights either. Only writing to `/var/lib/bluetooth` and restarting the service are done with administrator rights, by the helper program `dualbooth-helper`. The app uses `/usr/libexec/dualbooth/dualbooth-helper` if it exists, and otherwise the one in the same directory as `dualbooth-tui`.

Backups are saved in `/var/lib/dualbooth/backups/<date and time>/`. They contain keys, so delete them when you no longer need them.

## Structure

| Crate | Role |
| --- | --- |
| `dualbooth-core` | Reads the registry, converts the keys and queries BlueZ. Does not touch the terminal |
| `dualbooth-tui` | User interface |
| `dualbooth-helper` | Helper program that runs with administrator rights |
| `dualbooth-testkit` | Creates test data with made-up keys |

## Try it without touching your system

If you set `DUALBOOTH_SANDBOX` to a directory, all writes and external commands are redirected to that directory. The app does not elevate privileges or query BlueZ. `[SANDBOX]` is shown at the top right of the screen.

```sh
cargo build --workspace
cargo run -p dualbooth-testkit -- /tmp/dualbooth-sandbox   # Create made-up data
DUALBOOTH_SANDBOX=/tmp/dualbooth-sandbox target/debug/dualbooth-tui
```

As the source, choose a file in `/tmp/dualbooth-sandbox/input/`. The C drive options come from `<dir>/mountinfo`, so your real drives are not listed. Add or remove lines in this file to try out changes in mounted drives.

`systemctl`, `systemd-run`, `busctl` and `elevate` in `<dir>` are shell scripts that you can replace. For example, make `systemctl` exit with a non-zero status to try out a failed restart.

## Tests

```sh
cargo test --workspace
```

Run the tests as a regular user. They fail as root, because the helper program refuses to run in a sandbox as root.

The tests for closing the terminal use `script` and `setsid` from util-linux to create a pseudo-terminal.
