"""Gmail email management service."""

from typing import List

from services.auth import get_gmail_service


def manage_email(account_name: str, email_id: str, operation: str) -> bool:
    """
    Manage email with various operations.
    
    Args:
        account_name: Name of the authenticated account
        email_id: ID of the email
        operation: Operation to perform (delete, archive, mark_read, mark_unread)
    
    Returns:
        True if successful, False otherwise
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    try:
        if operation == 'delete':
            service.users().messages().trash(userId='me', id=email_id).execute()
        elif operation == 'archive':
            service.users().messages().modify(
                userId='me',
                id=email_id,
                body={'removeLabelIds': ['INBOX']}
            ).execute()
        elif operation == 'mark_read':
            service.users().messages().modify(
                userId='me',
                id=email_id,
                body={'removeLabelIds': ['UNREAD']}
            ).execute()
        elif operation == 'mark_unread':
            service.users().messages().modify(
                userId='me',
                id=email_id,
                body={'addLabelIds': ['UNREAD']}
            ).execute()
        else:
            print(f"Unknown operation: {operation}")
            return False
        
        return True
        
    except Exception as e:
        print(f"Error managing email: {e}")
        return False


def delete_email(account_name: str, email_id: str, permanent: bool = False) -> bool:
    """
    Delete an email (move to trash or permanently delete).
    
    Args:
        account_name: Name of the authenticated account
        email_id: ID of the email
        permanent: If True, permanently delete; otherwise move to trash
    
    Returns:
        True if successful, False otherwise
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    try:
        if permanent:
            service.users().messages().delete(userId='me', id=email_id).execute()
        else:
            service.users().messages().trash(userId='me', id=email_id).execute()
        
        return True
        
    except Exception as e:
        print(f"Error deleting email: {e}")
        return False


def batch_modify_emails(account_name: str, email_ids: List[str], add_labels: List[str] = None,
                       remove_labels: List[str] = None) -> bool:
    """
    Modify multiple emails at once.
    
    Args:
        account_name: Name of the authenticated account
        email_ids: List of email IDs to modify
        add_labels: List of label IDs to add
        remove_labels: List of label IDs to remove
    
    Returns:
        True if successful, False otherwise
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    try:
        body = {'ids': email_ids}
        if add_labels:
            body['addLabelIds'] = add_labels
        if remove_labels:
            body['removeLabelIds'] = remove_labels
        
        service.users().messages().batchModify(userId='me', body=body).execute()
        return True
        
    except Exception as e:
        print(f"Error batch modifying emails: {e}")
        return False


def untrash_email(account_name: str, email_id: str) -> bool:
    """
    Restore an email from trash.
    
    Args:
        account_name: Name of the authenticated account
        email_id: ID of the email
    
    Returns:
        True if successful, False otherwise
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    try:
        service.users().messages().untrash(userId='me', id=email_id).execute()
        return True
        
    except Exception as e:
        print(f"Error untrashing email: {e}")
        return False
