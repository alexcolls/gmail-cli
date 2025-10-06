"""Gmail email reading and searching service."""

import base64
from typing import List, Dict, Optional

from services.auth import get_gmail_service


def list_emails(account_name: str, max_results: int = 10, label_ids: Optional[List[str]] = None) -> List[Dict]:
    """
    List emails from Gmail inbox.
    
    Args:
        account_name: Name of the authenticated account
        max_results: Maximum number of emails to return
        label_ids: Optional list of label IDs to filter by
    
    Returns:
        List of email dictionaries with basic info
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    try:
        # Get list of messages
        query_params = {'userId': 'me', 'maxResults': max_results}
        if label_ids:
            query_params['labelIds'] = label_ids
        
        results = service.users().messages().list(**query_params).execute()
        messages = results.get('messages', [])
        
        emails = []
        for message in messages:
            msg = service.users().messages().get(
                userId='me',
                id=message['id'],
                format='metadata',
                metadataHeaders=['From', 'Subject', 'Date']
            ).execute()
            
            # Extract headers
            headers = msg.get('payload', {}).get('headers', [])
            email_data = {'id': msg['id']}
            
            for header in headers:
                name = header['name'].lower()
                if name in ['from', 'subject', 'date']:
                    email_data[name] = header['value']
            
            email_data['snippet'] = msg.get('snippet', '')
            emails.append(email_data)
        
        return emails
        
    except Exception as e:
        print(f"Error listing emails: {e}")
        return []


def get_email(account_name: str, email_id: str) -> Optional[Dict]:
    """
    Get full email content.
    
    Args:
        account_name: Name of the authenticated account
        email_id: ID of the email to retrieve
    
    Returns:
        Dictionary with email content or None if not found
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    try:
        message = service.users().messages().get(
            userId='me',
            id=email_id,
            format='full'
        ).execute()
        
        # Extract headers
        headers = message.get('payload', {}).get('headers', [])
        email_data = {
            'id': message['id'],
            'thread_id': message.get('threadId'),
            'label_ids': message.get('labelIds', []),
            'snippet': message.get('snippet', '')
        }
        
        for header in headers:
            name = header['name'].lower()
            email_data[name] = header['value']
        
        # Extract body
        payload = message.get('payload', {})
        body = _get_body(payload)
        email_data['body'] = body
        
        return email_data
        
    except Exception as e:
        print(f"Error getting email: {e}")
        return None


def _get_body(payload: Dict) -> str:
    """Extract email body from payload."""
    body = ''
    
    if 'parts' in payload:
        for part in payload['parts']:
            if part['mimeType'] == 'text/plain':
                data = part['body'].get('data', '')
                if data:
                    body = base64.urlsafe_b64decode(data).decode('utf-8')
                    break
            elif part['mimeType'] == 'text/html' and not body:
                data = part['body'].get('data', '')
                if data:
                    body = base64.urlsafe_b64decode(data).decode('utf-8')
    else:
        data = payload.get('body', {}).get('data', '')
        if data:
            body = base64.urlsafe_b64decode(data).decode('utf-8')
    
    return body


def search_emails(account_name: str, query: str, max_results: int = 20) -> List[Dict]:
    """
    Search emails by query string.
    
    Args:
        account_name: Name of the authenticated account
        query: Gmail search query (e.g., 'from:someone@example.com')
        max_results: Maximum number of results to return
    
    Returns:
        List of matching emails
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    try:
        results = service.users().messages().list(
            userId='me',
            q=query,
            maxResults=max_results
        ).execute()
        
        messages = results.get('messages', [])
        
        emails = []
        for message in messages:
            msg = service.users().messages().get(
                userId='me',
                id=message['id'],
                format='metadata',
                metadataHeaders=['From', 'Subject', 'Date']
            ).execute()
            
            headers = msg.get('payload', {}).get('headers', [])
            email_data = {'id': msg['id']}
            
            for header in headers:
                name = header['name'].lower()
                if name in ['from', 'subject', 'date']:
                    email_data[name] = header['value']
            
            email_data['snippet'] = msg.get('snippet', '')
            emails.append(email_data)
        
        return emails
        
    except Exception as e:
        print(f"Error searching emails: {e}")
        return []


def get_unread_count(account_name: str) -> int:
    """
    Get the count of unread emails.
    
    Args:
        account_name: Name of the authenticated account
    
    Returns:
        Number of unread emails
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    try:
        results = service.users().messages().list(
            userId='me',
            q='is:unread',
            maxResults=1
        ).execute()
        
        return results.get('resultSizeEstimate', 0)
        
    except Exception as e:
        print(f"Error getting unread count: {e}")
        return 0
