# Changelog

## Unreleased

### Added

- Add persistent store and CLI over the component model (2026-12-06, `b3657e8`)

### Fixed

- --help prints usage to stdout and exits 0 (2026-12-15, `edc02f6`)
- mutex poison recovery via into_inner (2026-12-08, `f7f9d43`)

### Changed

- Replace CRUD stub with real clipboard backend (wl-clipboard/xclip/xsel) + persistent history (2026-12-07, `20f2e45`)
- clipboard-manager: real system clipboard integration (2026-12-07, `0640567`)
- Update wiki: Standardize format with AAA pattern, principles, architecture (2026-11-22, `8bbea43`)
