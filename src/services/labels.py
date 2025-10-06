"""Gmail labels management service."""

from typing import List, Dict

from services.auth import get_gmail_service


def list_labels(account_name: str) -> List[Dict]:
    """
    List all Gmail labels.
    
    Args:
        account_name: Name of the authenticated account
    
    Returns:
        List of label dictionaries
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    try:
        results = service.users().labels().list(userId='me').execute()
        labels = results.get('labels', [])
        
        formatted_labels = []
        for label in labels:
            formatted_labels.append({
                'id': label['id'],
                'name': label['name'],
                'type': label['type'].lower()
            })
        
        return formatted_labels
        
    except Exception as e:
        print(f"Error listing labels: {e}")
        return []


def create_label(account_name: str, label_name: str) -> bool:
    """
    Create a new Gmail label.
    
    Args:
        account_name: Name of the authenticated account
        label_name: Name of the new label
    
    Returns:
        True if successful, False otherwise
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    try:
        label = {
            'name': label_name,
            'labelListVisibility': 'labelShow',
            'messageListVisibility': 'show'
        }
        
        service.users().labels().create(userId='me', body=label).execute()
        return True
        
    except Exception as e:
        print(f"Error creating label: {e}")
        return False


def delete_label(account_name: str, label_id: str) -> bool:
    """
    Delete a Gmail label.
    
    Args:
        account_name: Name of the authenticated account
        label_id: ID of the label to delete
    
    Returns:
        True if successful, False otherwise
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    try:
        service.users().labels().delete(userId='me', id=label_id).execute()
        return True
        
    except Exception as e:
        print(f"Error deleting label: {e}")
        return False


def apply_label(account_name: str, email_id: str, label_name: str, action: str = 'add') -> bool:
    """
    Apply or remove a label from an email.
    
    Args:
        account_name: Name of the authenticated account
        email_id: ID of the email
        label_name: Name of the label
        action: 'add' or 'remove'
    
    Returns:
        True if successful, False otherwise
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    try:
        # First, find the label ID
        labels = service.users().labels().list(userId='me').execute()
        label_id = None
        
        for label in labels.get('labels', []):
            if label['name'].lower() == label_name.lower():
                label_id = label['id']
                break
        
        if not label_id:
            print(f"Label '{label_name}' not found")
            return False
        
        # Apply or remove the label
        if action == 'add':
            body = {'addLabelIds': [label_id]}
        else:
            body = {'removeLabelIds': [label_id]}
        
        service.users().messages().modify(
            userId='me',
            id=email_id,
            body=body
        ).execute()
        
        return True
        
    except Exception as e:
        print(f"Error applying label: {e}")
        return False


def get_label_id(account_name: str, label_name: str) -> str:
    """
    Get the ID of a label by its name.
    
    Args:
        account_name: Name of the authenticated account
        label_name: Name of the label
    
    Returns:
        Label ID or None if not found
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    try:
        labels = service.users().labels().list(userId='me').execute()
        
        for label in labels.get('labels', []):
            if label['name'].lower() == label_name.lower():
                return label['id']
        
        return None
        
    except Exception as e:
        print(f"Error getting label ID: {e}")
        return None
