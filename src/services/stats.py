"""Gmail account statistics service."""

from typing import Dict
from services.auth import get_gmail_service


def get_account_stats(account_name: str) -> Dict:
    """
    Get statistics for a Gmail account.
    
    Args:
        account_name: Name of the authenticated account
    
    Returns:
        Dictionary containing account statistics
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    stats = {}
    
    try:
        # Get profile information
        profile = service.users().getProfile(userId='me').execute()
        stats['email_address'] = profile.get('emailAddress', 'N/A')
        stats['total_emails'] = profile.get('messagesTotal', 0)
        stats['threads_total'] = profile.get('threadsTotal', 0)
        
        # Get unread count
        unread_result = service.users().messages().list(
            userId='me',
            q='is:unread',
            maxResults=1
        ).execute()
        stats['unread_emails'] = unread_result.get('resultSizeEstimate', 0)
        
        # Get inbox count
        inbox_result = service.users().messages().list(
            userId='me',
            labelIds=['INBOX'],
            maxResults=1
        ).execute()
        stats['inbox_count'] = inbox_result.get('resultSizeEstimate', 0)
        
        # Get sent count
        sent_result = service.users().messages().list(
            userId='me',
            labelIds=['SENT'],
            maxResults=1
        ).execute()
        stats['sent_count'] = sent_result.get('resultSizeEstimate', 0)
        
        # Get drafts count
        drafts_result = service.users().drafts().list(userId='me').execute()
        stats['drafts'] = len(drafts_result.get('drafts', []))
        
        # Storage information (approximate)
        stats['storage_used'] = 'N/A (use Gmail web UI)'
        stats['storage_limit'] = 'N/A (use Gmail web UI)'
        
    except Exception as e:
        print(f"Error getting account stats: {e}")
    
    return stats


def get_label_stats(account_name: str) -> Dict:
    """
    Get message counts by label.
    
    Args:
        account_name: Name of the authenticated account
    
    Returns:
        Dictionary of label names to message counts
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    label_stats = {}
    
    try:
        labels = service.users().labels().list(userId='me').execute()
        
        for label in labels.get('labels', []):
            label_name = label['name']
            label_id = label['id']
            
            # Get message count for this label
            result = service.users().messages().list(
                userId='me',
                labelIds=[label_id],
                maxResults=1
            ).execute()
            
            count = result.get('resultSizeEstimate', 0)
            label_stats[label_name] = count
            
    except Exception as e:
        print(f"Error getting label stats: {e}")
    
    return label_stats
