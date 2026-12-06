# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-12-06

### Added

- `Dir`: an open directory, under which paths are looked up with a
  `Resolve` policy: `Scope` (`Beneath`, `InRoot`, `Unrestricted`),
  `Symlinks` (`Follow`, `NoFollowLast`, `Deny`) and `same_mount`.
- `openat2` on Linux 5.6 and later; a userspace walk, one component at a
  time, elsewhere, on older kernels, and when every directory is checked.
- `OpenOptions`, with `check` on the opened handle and `check_dirs` on every
  directory of the lookup.
- `check`: `is_file`, `is_dir`, `single_link`, `max_len`, `same_device`, and
  on Linux and macOS `owned_by`, `owned_by_root_or`, `group_is`,
  `mode_excludes`, `only_owner_writes`, `no_setid`, `trusted_dir`.
- Operations on names under a directory: `create_dir`, `remove_file`,
  `remove_dir`, `rename`, `hard_link`, `symlink`, `read_link`,
  `metadata_at`, `symlink_metadata`.
