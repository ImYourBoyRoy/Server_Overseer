# Changelog

All notable changes to Server Overseer. The section for a version becomes the notes shown in the app's update dialog, so keep it short
and plain.

## [Unreleased]

## [0.2.0] - 2026-12-24

First public release. Working, not finished: see the README's status section for what has and has not run on real servers.

- Fleet overview with a "needs you" list and one-click fixes, updates and locked packages, safe restarts with a verdict, a service
  manager, bulk runs, change history and network tests.
- Desktop app for Linux, Windows and macOS (unsigned installers), a command line and an MCP server for AI agents.
- The app updates itself: it checks for a newer release, shows what is new and installs it only when you click, after checking its signature.
- Fixed: the Services tab no longer re-reads protection data in a loop against an older daemon; the Network tests page scrolls;
  trend summaries are rounded.
