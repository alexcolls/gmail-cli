"""Tests for authentication module."""

import pytest
from pathlib import Path


def test_credentials_directory_creation():
    """Test that credentials directory can be created."""
    from src.services.auth import get_credentials_dir
    
    creds_dir = get_credentials_dir()
    assert creds_dir.exists()
    assert creds_dir.is_dir()


def test_token_path_generation():
    """Test token file path generation."""
    from src.services.auth import get_token_path
    
    token_path = get_token_path('test_account')
    assert str(token_path).endswith('token_test_account.json')
    assert 'credentials' in str(token_path)
