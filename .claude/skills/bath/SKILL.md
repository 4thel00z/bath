---
name: bath
description: Use when managing environment-variable profiles with the bath CLI/TUI — creating or editing profiles from the shell (`bath set/unset/show/list/rm`), storing API keys or passwords encrypted with age (`bath set --secret`, Touch ID via age-plugin-se), exporting a profile into a shell with `eval "$(bath export ...)"`, switching credentials such as an S3/AWS profile, scripting or demoing the TUI, or debugging it. Triggers include ~/.bath.db, ~/.config/bath/config.toml, "bath export", "bath encryption init", and errors like "Query returned no rows" or "encryption is not set up".
---

# bath — environment-variable profiles

Named env-var profiles stored in SQLite at `$HOME/.bath.db`, edited with a CLI or a TUI and applied with `eval "$(bath export <profile>)"`. Repo: github.com/4thel00z/bath. Install: `cargo install bath` (CLI edit commands need ≥ 0.9, `--secret` ≥ 0.10, `--reveal` and TUI `Ctrl+R` ≥ 0.11). `bath --version` prints the installed version.

## CLI

| Command | Effect |
|---|---|
| `bath list` | profile names, sorted |
| `bath show <p> [--reveal]` | the profile as `NAME = value` lines; secrets print as `••••`, or decrypted with `--reveal` (Touch ID) |
| `bath set <p> NAME=VALUE...` | set vars; creates the profile; replacing a var keeps its position |
| `bath set <p> --secret NAME[=VALUE]...` | store encrypted; `NAME` alone reads a hidden prompt, or one line of piped stdin |
| `bath unset <p> NAME...` | remove vars; fails without changes if any name is not set |
| `bath rm <p>` | delete the profile and its secrets |
| `bath export <p> [-m prepend\|append\|replace]` | print `export NAME="...";` lines (default `prepend`) |
| `bath encryption init [--identity FILE]` | configure secrets (see below) |
| `bath` / `bath export` without a profile | TUI / interactive picker — never run these headless |

- Plain values are exported inside double quotes and `$` is not escaped, so `bath set p 'KEY=$OTHER_VAR'` (single-quoted) stores a reference that expands at `eval` time. This keeps a value out of the database without encryption.
- List vars (PATH, CFLAGS, LD_LIBRARY_PATH, ... and custom list defs) are split on their separator: `bath set p PATH=/a:/b` stores two parts. Unknown names are single values.
- Switching function for `~/.zshrc`:
  ```zsh
  verda() { eval "$(bath export verda -m replace)"; unset AWS_PROFILE AWS_SESSION_TOKEN; }
  ```

**Mode gotchas:** `prepend`/`append` merge with the variable's current value — scalars too, so with `CC` already set you get `CC="clang gcc"`. `replace` is right for credentials and other scalars but clobbers list vars (PATH becomes only the profile's entries). The mode applies to the whole export; there is no per-variable mode. Check with `env -i sh -c 'eval "$(bath export p)"; echo $PATH'`.

## Secrets (age encryption)

```bash
brew install age-plugin-se                  # macOS Secure Enclave keys for age
bath encryption init                        # creates ~/.config/bath/identity.txt, Touch ID protected
bath set aws --secret AWS_SECRET_ACCESS_KEY  # hidden prompt
eval "$(bath export aws -m replace)"        # Touch ID prompt, then exports plaintext
```

- `init` without `--identity` runs `age-plugin-se keygen --access-control=any-biometry-or-passcode`. With `--identity FILE` it uses an existing identity (`age-keygen` key, `age-plugin-yubikey`, ...); recipients are read from its `# public key:` lines. It writes `[encryption] backend = "age", identity, recipients` to `~/.config/bath/config.toml`.
- Each profile's secrets are one age ciphertext (a JSON map) in the `secrets(profile, ciphertext)` table; the profile's entries hold `{"Secret":{"name":"X"}}` placeholders. So `export` decrypts once (one Touch ID). `set --secret` on a profile that already has secrets decrypts first (one more Touch ID).
- `show`, `list`, the TUI and its export tab stay masked until asked: `bath show <p> --reveal`, or `Ctrl+R` / the `reveal` command in the TUI (shows them on the env and export tabs, hides on a second press or a profile switch; refused while the env buffer has unsaved edits).
- In the TUI a var that was a secret stays one when saved: an edited value (revealed or typed over `••••`) is encrypted again; typing over `••••` while hidden decrypts first. `bath set <p> NAME=value` turns it back into a plain value.
- Secrets are exported literally (`$`, backticks, `\` escaped); plain values keep `$VAR` expansion.
- A Touch ID prompt blocks the command until someone touches the sensor. In an agent session, tell the user before running `bath export` on a profile with secrets, or have them run it via `! ...`.
- Errors: `encryption is not set up; run bath encryption init` — no `[encryption]` section; `age-plugin-se not found in PATH` — install the plugin; `secret X of profile P has no stored value` — the entry exists but its value was never stored (e.g. the db was edited by hand).

## Storage and sandboxing

- `~/.bath.db` tables: `profiles(name UNIQUE, entries JSON)`, `custom_vars(name, kind, separator)` (defs), `items` (TUI library), `history` (def changes), `secrets(profile, ciphertext)`.
- `entries` is a JSON array of externally tagged serde values: `{"Path":{"path":"/a","program":"","version":""}}`, `{"CustomScalar":{"name":"N","value":"v"}}`, `{"CustomPart":{"name":"N","value":"v","separator":","}}`, `{"Secret":{"name":"N"}}`, and plain strings for builtins (`{"CC":"clang"}`, `{"LDLibraryPath":"/opt/lib"}`). Prefer `bath set` over writing SQL.
- Everything keys off `$HOME` and `$XDG_CONFIG_HOME`: run `HOME=/tmp/sandbox XDG_CONFIG_HOME=/tmp/sandbox/.config bath ...` to avoid touching real data. A missing profile gives `Query returned no rows` from `export` and `profile not found` from the other commands.

## TUI (for humans, or demos via vhs / `tmux send-keys`)

Tabs `1 <profile>.env · 2 profiles · 3 library · 4 defs · 5 export · 6 help`; `Tab`/`Alt+1..6` switch, `Ctrl+P` commands, `Ctrl+S` save, `Ctrl+R` show/hide secrets, `Ctrl+Q` quit. The env tab edits the profile as text (`NAME = value`, indented lines add list parts, `NAME [list ','] = a,b` defines a kind). The export tab: `m` cycles the mode, `y` copies. The repo README has the full key list.

## Developing bath

- CI checks: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.
- Releases are automated by release-plz: merging a `feat:` commit to master opens a `chore: release vX.Y.0` PR; merging that publishes to crates.io and creates the GitHub release.
- README GIFs (`assets/bath.gif` TUI, `assets/bath-cli.gif` CLI and secrets) are recorded with `vhs` in a scratch `HOME`; the tapes are not committed.

## Common mistakes

- Running `bath` or profile-less `bath export` headless — it waits on a TUI.
- `bath set p KEY=$VAR` with double quotes or none: the shell expands `$VAR` and stores the plaintext. Single-quote it, or use `--secret`.
- Using `-m replace` for a profile that also sets PATH-like vars.
- Expecting `bath unset` to delete the encrypted value at once: it is dropped on the next `set --secret`, or immediately when the profile has no secrets left.
