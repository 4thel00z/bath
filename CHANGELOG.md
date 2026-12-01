# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.11.0](https://github.com/4thel00z/bath/compare/v0.10.0...v0.11.0) - 2026-12-01

### Added

- reveal secrets in the TUI and with show --reveal

## [0.10.0](https://github.com/4thel00z/bath/compare/v0.9.0...v0.10.0) - 2026-11-30

### Added

- *(secrets)* age-encrypted secrets with Touch ID unlock

### Other

- add a Claude Code skill for bath

## [0.9.0](https://github.com/4thel00z/bath/compare/v0.8.0...v0.9.0) - 2026-11-30

### Added

- *(cli)* add list, show, set, unset and rm commands

## [0.8.0](https://github.com/4thel00z/bath/compare/v0.7.0...v0.8.0) - 2026-11-28

### Added

- *(tui)* def drafts with export preview and undoable history

## [0.7.0](https://github.com/4thel00z/bath/compare/v0.6.0...v0.7.0) - 2026-11-28

### Added

- *(tui)* library and defs as lists

## [0.6.0](https://github.com/4thel00z/bath/compare/v0.5.0...v0.6.0) - 2026-11-28

### Added

- *(tui)* edit profiles as text files

## [0.5.0](https://github.com/4thel00z/bath/compare/v0.4.1...v0.5.0) - 2026-11-28

### Added

- *(tui)* known-var catalog and syntax highlighting

## [0.4.1](https://github.com/4thel00z/bath/compare/v0.4.0...v0.4.1) - 2026-08-05

### Other

- refresh demo gif and document 0.4.0 TUI behavior

## [0.4.0](https://github.com/4thel00z/bath/compare/v0.3.3...v0.4.0) - 2026-08-05

### Added

- *(tui)* harden against data loss, terminal corruption, and input bugs

### Other

- *(release)* let release-plz own the 0.4.0 bump
- bump version to 0.4.0

## [0.3.3](https://github.com/4thel00z/bath/compare/v0.3.2...v0.3.3) - 2025-12-19

### Other

- rustfmt
- replace asciinema cast with gif demo
- document new TUI workflow and theming
- *(tui)* split modules and add single-view layout

## [0.3.2](https://github.com/4thel00z/bath/compare/v0.3.1...v0.3.2) - 2025-12-19

### Added

- *(tui)* add k9s-style panes and command palette
- export vars as single robust assignments

## [0.3.1](https://github.com/4thel00z/bath/compare/v0.3.0...v0.3.1) - 2025-12-19

### Fixed

- *(tui)* preserve env var type selection in editor
- *(tui)* prevent deleting the last profile
- *(db)* rename profiles without duplicating rows
- *(export)* shell-quote values and terminate statements
- *(config)* correct separators for include path vars

### Other

- automate releases with release-plz
- *(README)* small update to the title
- satisfy clippy items-after-test-module
- fix clippy warnings
- refresh README; add CI and pre-commit
