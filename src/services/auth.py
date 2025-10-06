"""Gmail OAuth2 authentication service."""

import os
import pickle
from pathlib import Path
from typing import Optional

from google.auth.transport.requests import Request
from google.oauth2.credentials import Credentials
from google_auth_oauthlib.flow import InstalledAppFlow
from googleapiclient.discovery import build

# Scopes required for Gmail API
SCOPES = [
    'https://www.googleapis.com/auth/gmail.readonly',
    'https://www.googleapis.com/auth/gmail.send',
    'https://www.googleapis.com/auth/gmail.modify',
    'https://www.googleapis.com/auth/gmail.labels',
    'https://www.googleapis.com/auth/gmail.settings.basic'
]


def get_credentials_dir() -> Path:
    """Get the credentials directory path."""
    credentials_dir = Path(__file__).parent.parent.parent / 'credentials'
    credentials_dir.mkdir(exist_ok=True)
    return credentials_dir


def get_token_path(account_name: str) -> Path:
    """Get the token file path for an account."""
    credentials_dir = get_credentials_dir()
    return credentials_dir / f'token_{account_name}.json'


def authenticate_gmail(account_name: str = 'primary'):
    """
    Authenticate with Gmail using OAuth2.
    
    Args:
        account_name: Name for this account's credentials
    
    Returns:
        Gmail API service object or None if authentication fails
    """
    creds = None
    token_path = get_token_path(account_name)
    
    # Load existing credentials
    if token_path.exists():
        try:
            creds = Credentials.from_authorized_user_file(str(token_path), SCOPES)
        except Exception as e:
            print(f"Error loading credentials: {e}")
            creds = None
    
    # If no valid credentials available, request authentication
    if not creds or not creds.valid:
        if creds and creds.expired and creds.refresh_token:
            try:
                creds.refresh(Request())
            except Exception as e:
                print(f"Error refreshing token: {e}")
                creds = None
        
        if not creds:
            # Get client configuration from environment
            client_id = os.getenv('GMAIL_CLIENT_ID')
            client_secret = os.getenv('GMAIL_CLIENT_SECRET')
            redirect_uri = os.getenv('GMAIL_REDIRECT_URI', 'http://localhost:8080')
            
            if not client_id or not client_secret:
                raise ValueError(
                    "Gmail API credentials not configured. "
                    "Please set GMAIL_CLIENT_ID and GMAIL_CLIENT_SECRET in .env file. "
                    "See docs/API_SETUP.md for instructions."
                )
            
            # Create client config for OAuth2
            client_config = {
                "installed": {
                    "client_id": client_id,
                    "client_secret": client_secret,
                    "redirect_uris": [redirect_uri, "http://localhost"],
                    "auth_uri": "https://accounts.google.com/o/oauth2/auth",
                    "token_uri": "https://oauth2.googleapis.com/token"
                }
            }
            
            try:
                flow = InstalledAppFlow.from_client_config(client_config, SCOPES)
                creds = flow.run_local_server(port=8080)
            except Exception as e:
                print(f"Error during OAuth flow: {e}")
                return None
        
        # Save credentials for future use
        try:
            with open(token_path, 'w') as token_file:
                token_file.write(creds.to_json())
            # Set secure permissions (read/write for owner only)
            token_path.chmod(0o600)
        except Exception as e:
            print(f"Error saving credentials: {e}")
    
    try:
        # Build and return Gmail API service
        service = build('gmail', 'v1', credentials=creds)
        return service
    except Exception as e:
        print(f"Error building Gmail service: {e}")
        return None


def get_gmail_service(account_name: str = 'primary'):
    """
    Get Gmail service for an account (must be already authenticated).
    
    Args:
        account_name: Name of the account
    
    Returns:
        Gmail API service object or None if not authenticated
    """
    token_path = get_token_path(account_name)
    
    if not token_path.exists():
        return None
    
    try:
        creds = Credentials.from_authorized_user_file(str(token_path), SCOPES)
        
        # Refresh if expired
        if creds and creds.expired and creds.refresh_token:
            creds.refresh(Request())
            # Save refreshed credentials
            with open(token_path, 'w') as token_file:
                token_file.write(creds.to_json())
        
        service = build('gmail', 'v1', credentials=creds)
        return service
    except Exception as e:
        print(f"Error getting Gmail service: {e}")
        return None


def list_authenticated_accounts() -> list:
    """
    List all authenticated accounts.
    
    Returns:
        List of account names
    """
    credentials_dir = get_credentials_dir()
    accounts = []
    
    for token_file in credentials_dir.glob('token_*.json'):
        account_name = token_file.stem.replace('token_', '')
        accounts.append(account_name)
    
    return accounts


def revoke_account(account_name: str) -> bool:
    """
    Revoke authentication for an account.
    
    Args:
        account_name: Name of the account to revoke
    
    Returns:
        True if successful, False otherwise
    """
    token_path = get_token_path(account_name)
    
    if not token_path.exists():
        return False
    
    try:
        token_path.unlink()
        return True
    except Exception as e:
        print(f"Error revoking account: {e}")
        return False
