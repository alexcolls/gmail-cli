# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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

[0.1.0]: https://github.com/yourusername/gmail-cli/releases/tag/v0.1.0
