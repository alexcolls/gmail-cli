# 📧 Gmail CLI

**Easy-to-use Gmail CLI for creating and managing accounts and stats from your terminal**

[![Python 3.9+](https://img.shields.io/badge/python-3.9+-blue.svg)](https://www.python.org/downloads/)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

## ✨ Features

### 🔐 Account Management
- **OAuth2 Authentication** - Securely connect to Gmail using Google's OAuth2
- **Multi-Account Support** - Manage multiple Gmail accounts simultaneously
- **Account Creation Automation** - Automate Gmail account signup with Selenium
- **Account Switching** - Easily switch between authenticated accounts

### ✉️ Email Operations
- **Send Emails** - Compose and send emails with attachment support
- **Read Emails** - View inbox and read messages
- **Search Emails** - Search using Gmail's powerful query syntax
- **Manage Emails** - Delete, archive, mark as read/unread

### 🏷️ Label Management
- **List Labels** - View all system and custom labels
- **Create Labels** - Create new custom labels
- **Apply Labels** - Add or remove labels from emails

### 📊 Statistics & Analytics
- Email counts by folder (Inbox, Sent, Drafts)
- Unread email count
- Total messages and threads
- Storage usage information

## 🚀 Quick Start

### Prerequisites

- Python 3.9 or higher
- Poetry (for dependency management)
- Gmail API credentials (see [Gmail API Setup](#-gmail-api-setup))

### Installation

1. **Clone the repository**
   ```bash
   git clone <repository-url>
   cd gmail-cli
   ```

2. **Install dependencies with Poetry**
   ```bash
   poetry install
   ```

3. **Configure environment variables**
   ```bash
   cp .env.sample .env
   # Edit .env with your Gmail API credentials
   ```

4. **Run the application**
   ```bash
   ./run.sh
   # Or manually:
   poetry run python src/main.py
   ```

## 🔧 Gmail API Setup

### Step 1: Create a Google Cloud Project

1. Go to the [Google Cloud Console](https://console.cloud.google.com/)
2. Click **Create Project** or select an existing project
3. Enter a project name (e.g., "Gmail CLI")
4. Click **Create**

### Step 2: Enable Gmail API

1. In your project, navigate to **APIs & Services > Library**
2. Search for "Gmail API"
3. Click on **Gmail API**
4. Click **Enable**

### Step 3: Create OAuth2 Credentials

1. Navigate to **APIs & Services > Credentials**
2. Click **Create Credentials > OAuth client ID**
3. If prompted, configure the OAuth consent screen:
   - Choose **External** user type
   - Fill in app name, user support email, and developer email
   - Add scopes: `gmail.readonly`, `gmail.send`, `gmail.modify`, `gmail.labels`
   - Add test users if needed
4. Return to **Credentials** and click **Create Credentials > OAuth client ID**
5. Select **Desktop app** as the application type
6. Name it (e.g., "Gmail CLI Desktop")
7. Click **Create**
8. Copy the **Client ID** and **Client Secret**

### Step 4: Configure Environment Variables

Edit `.env` file and add your credentials:

```bash
GMAIL_CLIENT_ID=your_client_id_here.apps.googleusercontent.com
GMAIL_CLIENT_SECRET=your_client_secret_here
GMAIL_REDIRECT_URI=http://localhost:8080
```

For detailed instructions, see [`docs/API_SETUP.md`](docs/API_SETUP.md)

## 📖 Usage Examples

### Authenticate an Account

1. Launch the CLI: `./run.sh`
2. Select option `[1] Authenticate Account`
3. Enter an account name (e.g., "personal")
4. A browser window will open for OAuth2 authentication
5. Grant the requested permissions
6. Authentication complete!

### Send an Email

1. Select `[5] Send Email`
2. Enter recipient email address
3. Enter subject line
4. Type email body (type 'END' on a new line to finish)
5. Optionally add attachments
6. Email sent!

### Search Emails

1. Select `[7] Search Emails`
2. Enter a Gmail search query, for example:
   - `from:example@gmail.com` - emails from a specific sender
   - `subject:meeting` - emails with "meeting" in subject
   - `is:unread` - unread emails
   - `has:attachment` - emails with attachments
   - `after:2025/01/01` - emails after a specific date

### Create a New Gmail Account (Automated)

1. Select `[2] Create New Account`
2. Enter first name, last name, desired username, and password
3. The browser will open and automate the signup process
4. **Important**: You may need to manually complete CAPTCHA and phone verification
5. Credentials will be saved automatically

## 📁 Project Structure

```
gmail-cli/
├── src/
│   ├── cli/                    # CLI interface
│   │   ├── banner.py           # ASCII art banner
│   │   ├── menu.py             # Interactive menu system
│   │   └── __init__.py
│   ├── services/               # Core services
│   │   ├── auth.py             # OAuth2 authentication
│   │   ├── email_sender.py     # Send emails
│   │   ├── email_reader.py     # Read and search emails
│   │   ├── email_manager.py    # Manage emails
│   │   ├── stats.py            # Account statistics
│   │   ├── labels.py           # Label management
│   │   └── account_creator.py  # Account automation
│   ├── utils/                  # Utility modules
│   │   ├── logger.py           # Logging configuration
│   │   ├── colors.py           # Terminal colors
│   │   ├── helpers.py          # Helper functions
│   │   └── __init__.py
│   └── main.py                 # Application entry point
├── credentials/                # OAuth2 tokens (git-ignored)
├── logs/                       # Application logs (git-ignored)
├── docs/                       # Documentation
├── tests/                      # Unit and integration tests
├── .env                        # Environment variables (git-ignored)
├── .env.sample                 # Environment template
├── pyproject.toml              # Poetry configuration
├── run.sh                      # Convenience run script
└── README.md                   # This file
```

## 🔒 Security & Privacy

- **OAuth2 Tokens**: Stored securely in `credentials/` directory with `600` permissions
- **Environment Variables**: Sensitive configuration stored in `.env` (git-ignored)
- **Local Storage**: All data stays on your machine
- **No External Services**: Direct communication with Gmail API only

## 🛠️ Development

### Running Tests

```bash
poetry run pytest
```

### Code Formatting

```bash
poetry run black src/
```

### Linting

```bash
poetry run flake8 src/
```

### Type Checking

```bash
poetry run mypy src/
```

## 🐛 Troubleshooting

### "Gmail API credentials not configured" Error

- Ensure you've set `GMAIL_CLIENT_ID` and `GMAIL_CLIENT_SECRET` in `.env`
- Verify credentials are from a valid OAuth2 client
- See [Gmail API Setup](#-gmail-api-setup) for detailed instructions

### Authentication Browser Window Not Opening

- Check if port 8080 is available
- Try changing `GMAIL_REDIRECT_URI` to a different port
- Ensure firewall isn't blocking local connections

### "Account not authenticated" Error

- Run option `[1] Authenticate Account` first
- Check if token files exist in `credentials/` directory
- Try re-authenticating if tokens have expired

### Account Creation Fails

- Google may require phone verification (complete manually)
- CAPTCHA challenges must be completed manually
- Username may already be taken - try a different one
- Ensure Chrome/Chromium is installed for Selenium

## 📝 Environment Variables

| Variable | Description | Default |
|----------|-------------|----------|
| `SAVE_LOGS` | Enable file logging | `true` |
| `GMAIL_CLIENT_ID` | OAuth2 Client ID | Required |
| `GMAIL_CLIENT_SECRET` | OAuth2 Client Secret | Required |
| `GMAIL_REDIRECT_URI` | OAuth2 Redirect URI | `http://localhost:8080` |
| `DEFAULT_ACCOUNT` | Default account name | `primary` |
| `HEADLESS_BROWSER` | Run browser in headless mode | `false` |
| `BROWSER_TIMEOUT` | Selenium timeout (seconds) | `30` |

## 📄 License

This project is licensed under the MIT License - see the [LICENSE](LICENSE) file for details.

## 🤝 Contributing

Contributions are welcome! Please feel free to submit a Pull Request.

## ⚠️ Disclaimer

This tool is for personal use and educational purposes. Always comply with Google's Terms of Service and respect rate limits. The automated account creation feature should be used responsibly and in accordance with Google's policies.

## 📚 Additional Documentation

- [Gmail API Setup Guide](docs/API_SETUP.md) - Detailed Gmail API configuration
- [Features Documentation](docs/FEATURES.md) - Complete feature descriptions

---

**Made with ❤️ for efficient email management**
