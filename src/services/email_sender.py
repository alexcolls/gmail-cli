"""Gmail email sending service."""

import base64
import mimetypes
from email.mime.audio import MIMEAudio
from email.mime.base import MIMEBase
from email.mime.image import MIMEImage
from email.mime.multipart import MIMEMultipart
from email.mime.text import MIMEText
from pathlib import Path
from typing import List, Optional

from services.auth import get_gmail_service


def create_message(to: str, subject: str, body: str, attachments: Optional[List[str]] = None) -> dict:
    """
    Create an email message.
    
    Args:
        to: Recipient email address
        subject: Email subject
        body: Email body (plain text)
        attachments: List of file paths to attach
    
    Returns:
        Dictionary containing the raw email message
    """
    message = MIMEMultipart()
    message['to'] = to
    message['subject'] = subject
    
    # Add body
    msg_body = MIMEText(body, 'plain')
    message.attach(msg_body)
    
    # Add attachments
    if attachments:
        for file_path in attachments:
            path = Path(file_path)
            if not path.exists():
                print(f"Warning: Attachment not found: {file_path}")
                continue
            
            content_type, encoding = mimetypes.guess_type(str(path))
            
            if content_type is None or encoding is not None:
                content_type = 'application/octet-stream'
            
            main_type, sub_type = content_type.split('/', 1)
            
            with open(path, 'rb') as file:
                if main_type == 'text':
                    msg = MIMEText(file.read().decode(), _subtype=sub_type)
                elif main_type == 'image':
                    msg = MIMEImage(file.read(), _subtype=sub_type)
                elif main_type == 'audio':
                    msg = MIMEAudio(file.read(), _subtype=sub_type)
                else:
                    msg = MIMEBase(main_type, sub_type)
                    msg.set_payload(file.read())
                    from email import encoders
                    encoders.encode_base64(msg)
            
            msg.add_header('Content-Disposition', 'attachment', filename=path.name)
            message.attach(msg)
    
    # Encode the message
    raw_message = base64.urlsafe_b64encode(message.as_bytes()).decode('utf-8')
    return {'raw': raw_message}


def send_email(
    account_name: str,
    to: str,
    subject: str,
    body: str,
    attachments: Optional[List[str]] = None
) -> bool:
    """
    Send an email via Gmail API.
    
    Args:
        account_name: Name of the authenticated account
        to: Recipient email address
        subject: Email subject
        body: Email body
        attachments: Optional list of file paths to attach
    
    Returns:
        True if successful, False otherwise
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    try:
        message = create_message(to, subject, body, attachments)
        result = service.users().messages().send(userId='me', body=message).execute()
        
        if result and 'id' in result:
            return True
        return False
        
    except Exception as e:
        print(f"Error sending email: {e}")
        return False


def send_draft(account_name: str, draft_id: str) -> bool:
    """
    Send a draft email.
    
    Args:
        account_name: Name of the authenticated account
        draft_id: ID of the draft to send
    
    Returns:
        True if successful, False otherwise
    """
    service = get_gmail_service(account_name)
    
    if not service:
        raise ValueError(f"Account '{account_name}' is not authenticated")
    
    try:
        result = service.users().drafts().send(
            userId='me',
            body={'id': draft_id}
        ).execute()
        
        return result is not None
        
    except Exception as e:
        print(f"Error sending draft: {e}")
        return False
