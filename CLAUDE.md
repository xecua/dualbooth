# dualbooth

A TUI application that reads the keys of Bluetooth devices paired in Windows from the registry and creates the settings for Linux (BlueZ) in `/var/lib/bluetooth`. Rust + ratatui.

<!--
Write only what Claude cannot learn by reading the repository. Do not describe the structure or file layout.
This file is loaded into the main session and every subagent, so do not put instructions for
a specific role here (those go in .claude/agents/ and .claude/skills/).
-->

## Verification

- Run all checks: `.claude/hooks/check.sh` (fmt, clippy and tests; exits with 3 until `Cargo.toml` exists)
- Run a single test: `cargo test -p <crate> <part of the test name>`
- Start the app: `cargo run -p dualbooth-tui`
- Check the screen: start the app in tmux, send keys and capture the screen. If tmux is not in PATH, run each command through `nix shell nixpkgs#tmux -c`.

  ```sh
  tmux -L dualbooth new-session -d -x 80 -y 24 'cargo run -p dualbooth-tui'
  tmux -L dualbooth send-keys Down Enter
  tmux -L dualbooth capture-pane -p -e > screen.ansi   # -e keeps colors and attributes
  tmux -L dualbooth kill-server
  ```

## UI assumptions (only for tasks that change the UI; see "Verification" for how to start the app and check the screen)

- Terminal sizes to check: 80×24 (minimum) and 120×40
- Color modes: dark background, light background, `NO_COLOR`
- Display languages: Japanese and English (switched by locale). Check that neither breaks the layout
- Where the action types (primary, secondary, dangerous), their styles and the colors are defined: `crates/dualbooth-tui/src/theme.rs`
- Main decisions users make on the screen: choose how to get the pairing keys / choose the adapter and device / check what will be written / check the result

## Conventions (that cannot be read from the code)

- Put logic in `crates/dualbooth-core` and the TUI in `crates/dualbooth-tui`. A GUI such as Qt will be added later, so core must not depend on ratatui or crossterm, nor do terminal input or output. Return progress, confirmations and errors as types, and let the frontend decide how to show them.
- Run the UI as a regular user. Move only the work that needs root into the helper program, and run it with whichever of pkexec / run0 / sudo / doas is available. The helper program must not trust its input and must validate the write destination itself.
- Define all on-screen text, both Japanese and English, in one place. Build strings that combine values and labels in shared functions too, not inside components.
- Before adding a dependency, check whether the standard library or an existing dependency can do the job.
- Write documentation in English. `README.ja.md` is the Japanese version of `README.md`; update both together.

## Precautions

- Link keys, LTKs and IRKs are secrets. Never put their values in logs, error messages, the screen or work records. Do not add hives or the contents of `/var/lib/bluetooth` from a real machine to the repository. Use made-up values for test data.
- Do not write to Windows. Treat hives as read-only (`reged -x` can export to the `.reg` format without interaction; `reged` is included in chntpw).
- During development, testing and review, do not write to the real `/var/lib/bluetooth` or restart the real bluetooth service. Make the write destination replaceable and check with a temporary directory. A human does the checks on a real machine.
- Not every value name in `BTHPORT\Parameters\Keys\<adapter>` is a device address (others such as `CentralIRK` are mixed in). BLE devices are subkeys, not values.

## Workflow

- Use `/dev-flow <request>` for new features and fixes (check requirements → design → design review → implementation → code/UX review → QA).
- Keep work records in `.dev-flow/<task ID>/`.
- Push to a remote, create or merge a PR, or do anything that affects production only when a human tells you to.
