# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.0.0] - 2026-12-27

Rewritten in Rust, as one program called `gmail`. Nothing carries over from 0.1.0: sign in again with
`gmail login`, and delete the old `.env` file and `credentials/` folder.

### Added
- Three ways to sign in: with Google, with your own Google app, or with an app password
- Commands for everything, with `--json` for scripts, in place of the numbered menu
- A full-screen inbox: run `gmail` alone
- Read whole messages and conversations, and download attachments
- Reply, reply to all, forward, and drafts, written in your own editor
- Restore, spam, stars, and permanent deletion if you allow it
- Changes to many messages at once, by search
- Filters, vacation reply and signature
- `gmail mcp`, which lets AI agents use Gmail through Google's own Gmail MCP server, with your approval
  before anything is sent
- Installers for Linux, macOS and Windows, and packages on Homebrew and crates.io

### Changed
- Sign-ins are kept in the system keyring instead of plain files
- Statistics are exact counts instead of estimates

### Fixed
- Message lists show the IDs that the other commands ask for
- A missing attachment stops the message instead of being left out
- Signing out also ends the access at Google

### Removed
- Automatic creation of Gmail accounts, which went against Google's rules and saved passwords as
  plain text
- The Python version

## [0.1.0] - 2025-10-06

### Added
- 🎉 Initial release of Gmail CLI
- ✉️ **Email Operations**
  - Send emails with attachment support
  - Read and list emails from inbox
  - Search emails using Gmail query syntax
  - Manage emails (delete, archive, mark read/unread)
- 🔐 **Account Management**
  - OAuth2 authentication with Gmail API
  - Multi-account support and switching
  - Automated Gmail account creation with Selenium
  - Secure credential storage
- 🏷️ **Label Management**
  - List all Gmail labels (system and custom)
  - Create new custom labels
  - Apply/remove labels from emails
- 📊 **Statistics & Analytics**
  - View email counts by folder
  - Check unread email count
  - Display account statistics
- 🎨 **User Interface**
  - Interactive terminal menu with color coding
  - ASCII art banner
  - Emoji-enhanced menu options
  - Keyboard interrupt handling
- 📝 **Logging**
  - Comprehensive file and console logging
  - Configurable via environment variables
- 📚 **Documentation**
  - Detailed README with setup instructions
  - Gmail API setup guide
  - Usage examples and troubleshooting
- 🧪 **Testing**
  - Basic test structure with pytest
  - Test coverage reporting configured

### Dependencies
- google-api-python-client ^2.184.0
- google-auth-httplib2 ^0.2.0
- google-auth-oauthlib ^1.2.2
- python-dotenv ^1.1.1
- selenium ^4.36.0
- webdriver-manager ^4.0.2

### Development Tools
- pytest ^8.4.2
- pytest-cov ^7.0.0
- black ^25.9.0
- flake8 ^7.3.0
- mypy ^1.18.2

[Unreleased]: https://github.com/alexcolls/gmail-cli/compare/v1.0.0...main
[1.0.0]: https://github.com/alexcolls/gmail-cli/compare/b59e568...v1.0.0
[0.1.0]: https://github.com/alexcolls/gmail-cli/tree/b59e568
