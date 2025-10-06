"""Interactive CLI menu for Gmail operations."""

import sys
import os
from pathlib import Path
from typing import Optional

# Add src directory to path
src_dir = Path(__file__).parent.parent
if str(src_dir) not in sys.path:
    sys.path.insert(0, str(src_dir))

# Load environment variables
try:
    from dotenv import load_dotenv
    load_dotenv()
except ImportError:
    pass

from cli.banner import print_banner, clear_screen
from utils.logger import setup_logging, get_logger
from utils.colors import Colors
from utils.helpers import pause, get_input, get_yes_no, print_header

# Set up logging
logger = setup_logging('gmail-cli')


class GmailMenu:
    """Interactive menu for Gmail CLI operations."""

    def __init__(self):
        """Initialize the menu."""
        self.running = True
        self.current_account = None

    def display_main_menu(self):
        """Display the main menu options."""
        print("\n" + "=" * 78)
        print("                          MAIN MENU - Select an Option")
        print("=" * 78 + "\n")
        
        # Authentication & Account Management
        print(Colors.bold("  📧 ACCOUNT MANAGEMENT"))
        print(f"  {Colors.info('[1]')} 🔐 Authenticate Account    - Connect to Gmail via OAuth2")
        print(f"  {Colors.info('[2]')} ➕ Create New Account     - Automate Gmail account creation")
        print(f"  {Colors.info('[3]')} 🔄 Switch Account         - Change active Gmail account")
        print(f"  {Colors.info('[4]')} 📊 Account Statistics     - View email stats and usage")
        print()
        
        # Email Operations
        print(Colors.bold("  ✉️  EMAIL OPERATIONS"))
        print(f"  {Colors.success('[5]')} 📨 Send Email             - Compose and send new email")
        print(f"  {Colors.success('[6]')} 📥 Read Emails            - View inbox and read messages")
        print(f"  {Colors.success('[7]')} 🔍 Search Emails          - Search emails by criteria")
        print(f"  {Colors.success('[8]')} 🗑️  Manage Emails         - Delete, archive, mark read/unread")
        print()
        
        # Label Management
        print(Colors.bold("  🏷️  LABEL MANAGEMENT"))
        print(f"  {Colors.warning('[9]')} 📋 List Labels            - View all Gmail labels")
        print(f"  {Colors.warning('[10]')} ➕ Create Label          - Create new custom label")
        print(f"  {Colors.warning('[11]')} 🏷️  Apply Labels          - Add/remove labels from emails")
        print()
        
        # Exit
        print(f"  {Colors.error('[0]')} 🚪 Exit                   - Quit the application")
        print()
        print("=" * 78)

    def get_choice(self) -> str:
        """Get user's menu choice."""
        try:
            choice = input(f"\n{Colors.info('Select an option [0-11]')}: ").strip()
            return choice
        except (EOFError, KeyboardInterrupt):
            print(f"\n\n{Colors.warning('⚠️  Interrupted by user')}")
            return "0"

    # ==================== TOOL 1: AUTHENTICATE ====================
    def tool_authenticate(self):
        """Authenticate with Gmail account."""
        clear_screen()
        print_header("🔐 AUTHENTICATE GMAIL ACCOUNT")
        
        print(Colors.info("This will open a browser window for OAuth2 authentication."))
        print(Colors.warning("\n⚠️  Make sure you have set up Gmail API credentials in .env file"))
        print(Colors.gray("(See docs/API_SETUP.md for instructions)"))
        
        account_name = get_input("\nEnter account name (e.g., 'primary', 'work')") or "primary"
        
        if not get_yes_no(f"Authenticate account '{account_name}'?", default=True):
            print(Colors.warning("Authentication cancelled"))
            pause()
            return
        
        logger.info(f"Tool: Authenticate - Account: {account_name}")
        print(f"\n{Colors.warning('⏳ Initializing authentication...')}")
        
        try:
            # Import here to avoid circular dependency
            from services.auth import authenticate_gmail
            
            service = authenticate_gmail(account_name)
            if service:
                self.current_account = account_name
                logger.info(f"Authentication successful - Account: {account_name}")
                print(f"\n{Colors.success('✓ Authentication successful!')}")
                print(f"  Account: {account_name}")
                print(f"  Status: {Colors.success('Connected')}")
            else:
                logger.error(f"Authentication failed - Account: {account_name}")
                print(f"\n{Colors.error('✗ Authentication failed')}")
                
        except Exception as e:
            logger.error(f"Authentication error - Account: {account_name}, Error: {str(e)}")
            print(f"\n{Colors.error(f'✗ Error: {str(e)}')}")
        
        pause()

    # ==================== TOOL 2: CREATE ACCOUNT ====================
    def tool_create_account(self):
        """Create a new Gmail account using automation."""
        clear_screen()
        print_header("➕ CREATE NEW GMAIL ACCOUNT")
        
        print(Colors.warning("⚠️  This tool uses browser automation to create Gmail accounts"))
        print(Colors.info("You may need to complete CAPTCHAs and phone verification manually"))
        print()
        
        if not get_yes_no("Continue with account creation?"):
            print(Colors.warning("Account creation cancelled"))
            pause()
            return
        
        # Get account details
        print(f"\n{Colors.bold('Enter new account details:')}")
        first_name = get_input("First name")
        last_name = get_input("Last name")
        username = get_input("Desired username (without @gmail.com)")
        password = get_input("Password")
        
        if not all([first_name, last_name, username, password]):
            print(Colors.error("\n✗ All fields are required"))
            pause()
            return
        
        logger.info(f"Tool: Create Account - Username: {username}@gmail.com")
        print(f"\n{Colors.warning('⏳ Starting browser automation...')}")
        print(Colors.gray("This may take several minutes. Please complete any CAPTCHAs when prompted."))
        
        try:
            from services.account_creator import create_gmail_account
            
            success = create_gmail_account(
                first_name=first_name,
                last_name=last_name,
                username=username,
                password=password
            )
            
            if success:
                logger.info(f"Account creation successful - Email: {username}@gmail.com")
                print(f"\n{Colors.success('✓ Account created successfully!')}")
                print(f"  Email: {username}@gmail.com")
                print(f"  Password: {'*' * len(password)}")
                print(f"\n{Colors.info('Credentials saved to credentials/ directory')}")
            else:
                logger.warning(f"Account creation failed - Username: {username}")
                print(f"\n{Colors.error('✗ Account creation failed')}")
                
        except Exception as e:
            logger.error(f"Account creation error - Username: {username}, Error: {str(e)}")
            print(f"\n{Colors.error(f'✗ Error: {str(e)}')}")
        
        pause()

    # ==================== TOOL 3: SWITCH ACCOUNT ====================
    def tool_switch_account(self):
        """Switch to a different Gmail account."""
        clear_screen()
        print_header("🔄 SWITCH GMAIL ACCOUNT")
        
        # List available accounts
        credentials_dir = Path(__file__).parent.parent.parent / 'credentials'
        if not credentials_dir.exists():
            print(Colors.error("No authenticated accounts found"))
            pause()
            return
        
        accounts = [f.stem.replace('token_', '') for f in credentials_dir.glob('token_*.json')]
        
        if not accounts:
            print(Colors.error("No authenticated accounts found"))
            print(Colors.info("\nPlease authenticate an account first (Option 1)"))
            pause()
            return
        
        print(Colors.info("Available accounts:"))
        for i, account in enumerate(accounts, 1):
            status = "✓ Active" if account == self.current_account else ""
            print(f"  [{i}] {account} {Colors.success(status) if status else ''}")
        
        choice = get_input(f"\nSelect account [1-{len(accounts)}]")
        
        try:
            idx = int(choice) - 1
            if 0 <= idx < len(accounts):
                self.current_account = accounts[idx]
                logger.info(f"Switched to account: {self.current_account}")
                print(f"\n{Colors.success(f'✓ Switched to account: {self.current_account}')}")
            else:
                print(Colors.error("Invalid selection"))
        except ValueError:
            print(Colors.error("Invalid input"))
        
        pause()

    # ==================== TOOL 4: STATISTICS ====================
    def tool_statistics(self):
        """Display account statistics."""
        clear_screen()
        print_header("📊 ACCOUNT STATISTICS")
        
        if not self.current_account:
            print(Colors.error("No account selected. Please authenticate first (Option 1)"))
            pause()
            return
        
        print(f"Account: {Colors.info(self.current_account)}\n")
        print(Colors.warning("⏳ Fetching statistics..."))
        
        try:
            from services.stats import get_account_stats
            
            stats = get_account_stats(self.current_account)
            
            logger.info(f"Statistics fetched for account: {self.current_account}")
            
            print(f"\n{Colors.bold('Email Statistics:')}")
            print(f"  Total Emails:    {stats.get('total_emails', 'N/A')}")
            print(f"  Unread Emails:   {stats.get('unread_emails', 'N/A')}")
            print(f"  Inbox Count:     {stats.get('inbox_count', 'N/A')}")
            print(f"  Sent Count:      {stats.get('sent_count', 'N/A')}")
            print(f"  Drafts:          {stats.get('drafts', 'N/A')}")
            print()
            print(f"{Colors.bold('Storage:')}")
            print(f"  Used:            {stats.get('storage_used', 'N/A')}")
            print(f"  Limit:           {stats.get('storage_limit', 'N/A')}")
            
        except Exception as e:
            logger.error(f"Statistics error - Account: {self.current_account}, Error: {str(e)}")
            print(f"\n{Colors.error(f'✗ Error: {str(e)}')}")
        
        pause()

    # ==================== TOOL 5: SEND EMAIL ====================
    def tool_send_email(self):
        """Send an email."""
        clear_screen()
        print_header("📨 SEND EMAIL")
        
        if not self.current_account:
            print(Colors.error("No account selected. Please authenticate first (Option 1)"))
            pause()
            return
        
        print(f"From: {Colors.info(self.current_account)}\n")
        
        to_email = get_input("To (recipient email)")
        subject = get_input("Subject")
        
        print(Colors.info("\nEnter message body (type 'END' on a new line to finish):"))
        body_lines = []
        while True:
            try:
                line = input()
                if line.strip() == 'END':
                    break
                body_lines.append(line)
            except (EOFError, KeyboardInterrupt):
                break
        
        body = '\n'.join(body_lines)
        
        if not all([to_email, subject, body]):
            print(Colors.error("\n✗ All fields are required"))
            pause()
            return
        
        # Ask about attachments
        has_attachments = get_yes_no("Add attachments?")
        attachments = []
        if has_attachments:
            print(Colors.info("Enter attachment paths (one per line, empty line to finish):"))
            while True:
                path = get_input("File path")
                if not path:
                    break
                attachments.append(path)
        
        print(f"\n{Colors.warning('⏳ Sending email...')}")
        
        try:
            from services.email_sender import send_email
            
            success = send_email(
                account_name=self.current_account,
                to=to_email,
                subject=subject,
                body=body,
                attachments=attachments
            )
            
            if success:
                logger.info(f"Email sent successfully - To: {to_email}")
                print(f"\n{Colors.success('✓ Email sent successfully!')}")
            else:
                logger.warning(f"Email send failed - To: {to_email}")
                print(f"\n{Colors.error('✗ Failed to send email')}")
                
        except Exception as e:
            logger.error(f"Email send error - To: {to_email}, Error: {str(e)}")
            print(f"\n{Colors.error(f'✗ Error: {str(e)}')}")
        
        pause()

    # ==================== TOOL 6: READ EMAILS ====================
    def tool_read_emails(self):
        """Read emails from inbox."""
        clear_screen()
        print_header("📥 READ EMAILS")
        
        if not self.current_account:
            print(Colors.error("No account selected. Please authenticate first (Option 1)"))
            pause()
            return
        
        print(f"Account: {Colors.info(self.current_account)}\n")
        
        max_results = get_input("Number of emails to fetch (default: 10)") or "10"
        try:
            max_results = int(max_results)
        except ValueError:
            max_results = 10
        
        print(f"\n{Colors.warning('⏳ Fetching emails...')}")
        
        try:
            from services.email_reader import list_emails
            
            emails = list_emails(self.current_account, max_results=max_results)
            
            logger.info(f"Fetched {len(emails)} emails from account: {self.current_account}")
            
            if not emails:
                print(f"\n{Colors.warning('No emails found')}")
            else:
                print(f"\n{Colors.success(f'Found {len(emails)} emails:')}\n")
                for i, email in enumerate(emails, 1):
                    print(f"{Colors.bold(f'[{i}]')} From: {email.get('from', 'Unknown')}")
                    print(f"     Subject: {email.get('subject', 'No subject')}")
                    print(f"     Date: {email.get('date', 'Unknown')}")
                    print(f"     {Colors.gray('─' * 70)}")
                
        except Exception as e:
            logger.error(f"Read emails error - Account: {self.current_account}, Error: {str(e)}")
            print(f"\n{Colors.error(f'✗ Error: {str(e)}')}")
        
        pause()

    # ==================== TOOL 7: SEARCH EMAILS ====================
    def tool_search_emails(self):
        """Search for emails."""
        clear_screen()
        print_header("🔍 SEARCH EMAILS")
        
        if not self.current_account:
            print(Colors.error("No account selected. Please authenticate first (Option 1)"))
            pause()
            return
        
        print(f"Account: {Colors.info(self.current_account)}\n")
        print(Colors.gray("Search examples: 'from:someone@example.com', 'subject:meeting', 'is:unread'"))
        
        query = get_input("Search query")
        if not query:
            print(Colors.error("Search query required"))
            pause()
            return
        
        print(f"\n{Colors.warning('⏳ Searching...')}")
        
        try:
            from services.email_reader import search_emails
            
            results = search_emails(self.current_account, query)
            
            logger.info(f"Search completed - Query: {query}, Results: {len(results)}")
            
            if not results:
                print(f"\n{Colors.warning('No results found')}")
            else:
                print(f"\n{Colors.success(f'Found {len(results)} emails:')}\n")
                for i, email in enumerate(results, 1):
                    print(f"{Colors.bold(f'[{i}]')} {email.get('snippet', 'No preview')}")
                
        except Exception as e:
            logger.error(f"Search error - Query: {query}, Error: {str(e)}")
            print(f"\n{Colors.error(f'✗ Error: {str(e)}')}")
        
        pause()

    # ==================== TOOL 8: MANAGE EMAILS ====================
    def tool_manage_emails(self):
        """Manage emails (delete, archive, mark read/unread)."""
        clear_screen()
        print_header("🗑️  MANAGE EMAILS")
        
        if not self.current_account:
            print(Colors.error("No account selected. Please authenticate first (Option 1)"))
            pause()
            return
        
        print(Colors.info("Email management operations:\n"))
        print("  [1] Delete emails")
        print("  [2] Archive emails")
        print("  [3] Mark as read")
        print("  [4] Mark as unread")
        print("  [0] Back to main menu")
        
        choice = get_input("\nSelect operation [0-4]")
        
        if choice == "0":
            return
        
        email_id = get_input("Enter email ID")
        if not email_id:
            print(Colors.error("Email ID required"))
            pause()
            return
        
        print(f"\n{Colors.warning('⏳ Processing...')}")
        
        try:
            from services.email_manager import manage_email
            
            operations = {
                "1": "delete",
                "2": "archive",
                "3": "mark_read",
                "4": "mark_unread"
            }
            
            operation = operations.get(choice)
            if operation:
                success = manage_email(self.current_account, email_id, operation)
                
                if success:
                    logger.info(f"Email {operation} successful - ID: {email_id}")
                    print(f"\n{Colors.success(f'✓ Email {operation} successful!')}")
                else:
                    logger.warning(f"Email {operation} failed - ID: {email_id}")
                    print(f"\n{Colors.error(f'✗ Operation failed')}")
            else:
                print(Colors.error("Invalid operation"))
                
        except Exception as e:
            logger.error(f"Manage email error - ID: {email_id}, Error: {str(e)}")
            print(f"\n{Colors.error(f'✗ Error: {str(e)}')}")
        
        pause()

    # ==================== TOOL 9: LIST LABELS ====================
    def tool_list_labels(self):
        """List all Gmail labels."""
        clear_screen()
        print_header("📋 LIST LABELS")
        
        if not self.current_account:
            print(Colors.error("No account selected. Please authenticate first (Option 1)"))
            pause()
            return
        
        print(f"Account: {Colors.info(self.current_account)}\n")
        print(Colors.warning("⏳ Fetching labels..."))
        
        try:
            from services.labels import list_labels
            
            labels = list_labels(self.current_account)
            
            logger.info(f"Fetched {len(labels)} labels from account: {self.current_account}")
            
            system_labels = [l for l in labels if l.get('type') == 'system']
            user_labels = [l for l in labels if l.get('type') == 'user']
            
            print(f"\n{Colors.bold('System Labels:')}")
            for label in system_labels:
                print(f"  • {label.get('name')}")
            
            print(f"\n{Colors.bold('User Labels:')}")
            if user_labels:
                for label in user_labels:
                    print(f"  • {label.get('name')}")
            else:
                print(Colors.gray("  No user labels found"))
                
        except Exception as e:
            logger.error(f"List labels error - Account: {self.current_account}, Error: {str(e)}")
            print(f"\n{Colors.error(f'✗ Error: {str(e)}')}")
        
        pause()

    # ==================== TOOL 10: CREATE LABEL ====================
    def tool_create_label(self):
        """Create a new Gmail label."""
        clear_screen()
        print_header("➕ CREATE LABEL")
        
        if not self.current_account:
            print(Colors.error("No account selected. Please authenticate first (Option 1)"))
            pause()
            return
        
        print(f"Account: {Colors.info(self.current_account)}\n")
        
        label_name = get_input("Enter label name")
        if not label_name:
            print(Colors.error("Label name required"))
            pause()
            return
        
        print(f"\n{Colors.warning('⏳ Creating label...')}")
        
        try:
            from services.labels import create_label
            
            success = create_label(self.current_account, label_name)
            
            if success:
                logger.info(f"Label created successfully - Name: {label_name}")
                print(f"\n{Colors.success(f'✓ Label \"{label_name}\" created successfully!')}")
            else:
                logger.warning(f"Label creation failed - Name: {label_name}")
                print(f"\n{Colors.error('✗ Failed to create label')}")
                
        except Exception as e:
            logger.error(f"Create label error - Name: {label_name}, Error: {str(e)}")
            print(f"\n{Colors.error(f'✗ Error: {str(e)}')}")
        
        pause()

    # ==================== TOOL 11: APPLY LABELS ====================
    def tool_apply_labels(self):
        """Apply or remove labels from emails."""
        clear_screen()
        print_header("🏷️  APPLY LABELS")
        
        if not self.current_account:
            print(Colors.error("No account selected. Please authenticate first (Option 1)"))
            pause()
            return
        
        print(f"Account: {Colors.info(self.current_account)}\n")
        
        email_id = get_input("Enter email ID")
        label_name = get_input("Enter label name")
        
        if not all([email_id, label_name]):
            print(Colors.error("Both email ID and label name are required"))
            pause()
            return
        
        action = get_input("Action (add/remove)") or "add"
        
        print(f"\n{Colors.warning('⏳ Processing...')}")
        
        try:
            from services.labels import apply_label
            
            success = apply_label(self.current_account, email_id, label_name, action)
            
            if success:
                logger.info(f"Label {action} successful - Email: {email_id}, Label: {label_name}")
                print(f"\n{Colors.success(f'✓ Label {action} successful!')}")
            else:
                logger.warning(f"Label {action} failed - Email: {email_id}, Label: {label_name}")
                print(f"\n{Colors.error(f'✗ Operation failed')}")
                
        except Exception as e:
            logger.error(f"Apply label error - Error: {str(e)}")
            print(f"\n{Colors.error(f'✗ Error: {str(e)}')}")
        
        pause()

    # ==================== MAIN RUN LOOP ====================
    def run(self):
        """Run the interactive menu."""
        clear_screen()
        print_banner()
        
        print(Colors.info("\n✨ Welcome to Gmail CLI! ✨\n"))
        print(Colors.gray("Tip: Make sure you have configured your Gmail API credentials in .env"))
        
        pause()
        
        while self.running:
            clear_screen()
            print_banner()
            
            # Show current account status
            if self.current_account:
                print(f"\n{Colors.success(f'🔗 Connected: {self.current_account}')}")
            else:
                print(f"\n{Colors.warning('⚠️  No account connected - Authenticate first (Option 1)')}")
            
            self.display_main_menu()
            
            choice = self.get_choice()
            
            if choice == "1":
                self.tool_authenticate()
            elif choice == "2":
                self.tool_create_account()
            elif choice == "3":
                self.tool_switch_account()
            elif choice == "4":
                self.tool_statistics()
            elif choice == "5":
                self.tool_send_email()
            elif choice == "6":
                self.tool_read_emails()
            elif choice == "7":
                self.tool_search_emails()
            elif choice == "8":
                self.tool_manage_emails()
            elif choice == "9":
                self.tool_list_labels()
            elif choice == "10":
                self.tool_create_label()
            elif choice == "11":
                self.tool_apply_labels()
            elif choice == "0":
                self.running = False
                clear_screen()
                print("\n" + Colors.success("=" * 78))
                print(Colors.success("                    Thank you for using Gmail CLI!"))
                print(Colors.success("                         Happy Emailing! 📧"))
                print(Colors.success("=" * 78) + "\n")
            else:
                print(f"\n{Colors.error('✗ Invalid choice. Please select 0-11.')}")
                pause()


def start_cli():
    """Start the CLI application."""
    try:
        logger.info("Gmail CLI started")
        menu = GmailMenu()
        menu.run()
        logger.info("Gmail CLI exited normally")
    except KeyboardInterrupt:
        logger.warning("Application interrupted by user")
        print(f"\n\n{Colors.warning('⚠️  Application interrupted by user')}")
        print(Colors.gray("Exiting...\n"))
        sys.exit(0)
    except Exception as e:
        logger.error(f"Fatal error in CLI: {str(e)}")
        print(f"\n{Colors.error(f'✗ Fatal error: {str(e)}')}\n")
        sys.exit(1)
