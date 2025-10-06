"""Helper functions for CLI interactions."""

import os
import sys
from typing import Optional


def clear_screen():
    """Clear the terminal screen."""
    os.system('clear' if os.name == 'posix' else 'cls')


def pause():
    """Pause and wait for user input."""
    try:
        input("\n\033[90mPress Enter to continue...\033[0m")
    except (EOFError, KeyboardInterrupt):
        pass


def get_input(prompt: str, color: str = "\033[96m") -> Optional[str]:
    """
    Get input from user with colored prompt.
    
    Args:
        prompt: The prompt message
        color: ANSI color code for prompt
    
    Returns:
        User input string or None if cancelled
    """
    try:
        value = input(f"{color}{prompt}: \033[0m").strip()
        return value if value else None
    except (EOFError, KeyboardInterrupt):
        print("\n\033[93m⚠️  Input cancelled\033[0m")
        return None


def get_yes_no(prompt: str, default: bool = False) -> bool:
    """
    Get yes/no confirmation from user.
    
    Args:
        prompt: The prompt message
        default: Default value if user just presses Enter
    
    Returns:
        True if yes, False if no
    """
    default_str = "Y/n" if default else "y/N"
    try:
        response = input(f"\n\033[96m{prompt} ({default_str}): \033[0m").strip().lower()
        if not response:
            return default
        return response in ['y', 'yes']
    except (EOFError, KeyboardInterrupt):
        return default


def get_choice(options: list, prompt: str = "Select an option") -> Optional[str]:
    """
    Get a choice from user with validation.
    
    Args:
        options: List of valid options
        prompt: The prompt message
    
    Returns:
        Selected option or None if cancelled
    """
    try:
        choice = input(f"\n\033[96m{prompt}: \033[0m").strip()
        return choice if choice in options else None
    except (EOFError, KeyboardInterrupt):
        print("\n\033[93m⚠️  Selection cancelled\033[0m")
        return None


def print_separator(char: str = "=", length: int = 78):
    """Print a separator line."""
    print(char * length)


def print_header(title: str, width: int = 78):
    """Print a centered header."""
    print("\n" + "=" * width)
    print(title.center(width))
    print("=" * width + "\n")


def validate_email(email: str) -> bool:
    """
    Basic email validation.
    
    Args:
        email: Email address to validate
    
    Returns:
        True if valid format, False otherwise
    """
    return '@' in email and '.' in email.split('@')[1] if '@' in email else False
