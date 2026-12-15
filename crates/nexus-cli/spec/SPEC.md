# nexus

`nexus` is the entrypoint of NexusRust, a lean desktop browser. With no
subcommand it opens the browser window. The diagnostics subcommands share the
same binary.

This spec covers the command line surface. The window, tab management and the
network stack are verified by Rust unit tests and the smoke run described in
`ARCHITECTURE.md`, not by these cases: a window is not a deterministic stdout
stream.

## Inputs

- `nexus` with no subcommand: opens the window, restores the saved session when
  `tabs.restore_session` is on.
- `nexus --url <URL>`: opens the window and adds one tab for `URL`.
- `nexus --no-window`: the same startup path without a window; loads the
  profile, restores the session, prints a report, exits. Used by CI.
- `nexus limits`: no arguments, no files.
- `nexus config [--path <file>]`: optionally reads a TOML configuration file.
- `nexus doctor [--config <file>]`: optionally reads a TOML configuration file.

## Outputs

- `limits`: the default resource limits as `key = value` lines, exit 0.
- `config` with no `--path`: the built-in defaults serialised as TOML, exit 0.
- `config --path <file>`: the loaded configuration as TOML, exit 0.
- `doctor`: build version, target, a config check line and the crate list,
  exit 0. Version and target vary per build and are not covered by a case.
- `--no-window`: five lines: `window: skipped (--no-window)`, the profile
  directory, `config: ok`, `tabs restored: <count>`, and
  `filters: <lists> lists, <rules> rules`, exit 0.

## Errors

- An invalid configuration file is refused: `nexus` writes
  `nexus: <reason>` to stderr and exits 1. It never falls back to the defaults
  and never starts with a partially applied configuration.
- A missing file is an error, not an empty configuration.
- `--url` with something that is not a URL is refused: exit 1, no window.
- A profile that cannot be opened (a second instance holding `session.redb`, a
  read-only directory) is reported on stderr, exit 1.
- Unknown flags and unknown subcommands are rejected by the argument parser
  with exit code 2.

## Out of scope

- Window pixels: covered by the smoke run, not by a case.
- Network access and telemetry (there is none).
- Reading or writing the user configuration directory: Phase 1 resolves the
  path but has no settings UI, so only `--path` is covered here.

## Open questions

None for the command line surface. Product decisions still open are tracked in
`ARCHITECTURE.md` under "Open decisions".
