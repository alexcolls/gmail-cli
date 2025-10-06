"""Gmail account creation automation service."""

import os
import time
import json
from pathlib import Path
from typing import Optional

from selenium import webdriver
from selenium.webdriver.common.by import By
from selenium.webdriver.support.ui import WebDriverWait
from selenium.webdriver.support import expected_conditions as EC
from selenium.common.exceptions import TimeoutException, NoSuchElementException
from webdriver_manager.chrome import ChromeDriverManager
from selenium.webdriver.chrome.service import Service


def create_gmail_account(
    first_name: str,
    last_name: str,
    username: str,
    password: str,
    birth_month: str = "January",
    birth_day: str = "1",
    birth_year: str = "1990",
    gender: str = "Rather not say"
) -> bool:
    """
    Automate Gmail account creation using Selenium.
    
    Args:
        first_name: First name for the account
        last_name: Last name for the account
        username: Desired username (without @gmail.com)
        password: Account password
        birth_month: Birth month (default: January)
        birth_day: Birth day (default: 1)
        birth_year: Birth year (default: 1990)
        gender: Gender selection (default: Rather not say)
    
    Returns:
        True if successful, False otherwise
    """
    driver = None
    
    try:
        # Set up Chrome options
        chrome_options = webdriver.ChromeOptions()
        
        headless = os.getenv('HEADLESS_BROWSER', 'false').lower() == 'true'
        if headless:
            chrome_options.add_argument('--headless')
        
        chrome_options.add_argument('--no-sandbox')
        chrome_options.add_argument('--disable-dev-shm-usage')
        chrome_options.add_argument('--disable-blink-features=AutomationControlled')
        chrome_options.add_experimental_option("excludeSwitches", ["enable-automation"])
        chrome_options.add_experimental_option('useAutomationExtension', False)
        
        # Initialize driver
        service = Service(ChromeDriverManager().install())
        driver = webdriver.Chrome(service=service, options=chrome_options)
        
        # Navigate to Gmail signup
        print("Navigating to Gmail signup page...")
        driver.get("https://accounts.google.com/signup")
        
        wait = WebDriverWait(driver, int(os.getenv('BROWSER_TIMEOUT', '30')))
        
        # Fill in first name
        print("Entering first name...")
        first_name_input = wait.until(
            EC.presence_of_element_located((By.NAME, "firstName"))
        )
        first_name_input.send_keys(first_name)
        
        # Fill in last name
        print("Entering last name...")
        last_name_input = driver.find_element(By.NAME, "lastName")
        last_name_input.send_keys(last_name)
        
        # Click Next
        next_button = driver.find_element(By.XPATH, "//span[text()='Next']")
        next_button.click()
        
        time.sleep(2)
        
        # Fill in birthday and gender
        print("Entering birthday and gender...")
        try:
            birth_day_input = wait.until(
                EC.presence_of_element_located((By.NAME, "day"))
            )
            birth_day_input.send_keys(birth_day)
            
            birth_year_input = driver.find_element(By.NAME, "year")
            birth_year_input.send_keys(birth_year)
            
            # Select month from dropdown
            month_dropdown = driver.find_element(By.ID, "month")
            month_dropdown.click()
            month_option = driver.find_element(
                By.XPATH,
                f"//option[contains(text(), '{birth_month}')]"
            )
            month_option.click()
            
            # Select gender
            gender_dropdown = driver.find_element(By.ID, "gender")
            gender_dropdown.click()
            time.sleep(1)
            
            # Click Next
            next_button = driver.find_element(By.XPATH, "//span[text()='Next']")
            next_button.click()
            
            time.sleep(2)
        except (TimeoutException, NoSuchElementException) as e:
            print(f"Error filling birthday/gender: {e}")
        
        # Choose custom username
        print("Entering custom username...")
        try:
            create_own_gmail = wait.until(
                EC.presence_of_element_located(
                    (By.XPATH, "//span[contains(text(), 'Create your own Gmail address')]")
                )
            )
            create_own_gmail.click()
            time.sleep(1)
            
            username_input = driver.find_element(By.NAME, "Username")
            username_input.send_keys(username)
            
            # Click Next
            next_button = driver.find_element(By.XPATH, "//span[text()='Next']")
            next_button.click()
            
            time.sleep(2)
        except (TimeoutException, NoSuchElementException) as e:
            print(f"Error setting username: {e}")
        
        # Enter password
        print("Entering password...")
        try:
            password_input = wait.until(
                EC.presence_of_element_located((By.NAME, "Passwd"))
            )
            password_input.send_keys(password)
            
            confirm_password_input = driver.find_element(By.NAME, "PasswdAgain")
            confirm_password_input.send_keys(password)
            
            # Click Next
            next_button = driver.find_element(By.XPATH, "//span[text()='Next']")
            next_button.click()
            
            time.sleep(3)
        except (TimeoutException, NoSuchElementException) as e:
            print(f"Error setting password: {e}")
            return False
        
        # Handle phone verification (user must complete manually)
        print("\n" + "="*70)
        print("IMPORTANT: Phone verification may be required!")
        print("Please complete any CAPTCHA or phone verification in the browser window.")
        print("The script will wait for you to complete these steps...")
        print("="*70 + "\n")
        
        # Wait for user to complete verification (check if we reach agreement page)
        try:
            wait_long = WebDriverWait(driver, 300)  # 5 minutes
            wait_long.until(
                EC.presence_of_element_located(
                    (By.XPATH, "//span[contains(text(), 'I agree')]")
                )
            )
            
            # Click I agree
            print("Clicking 'I agree' on terms...")
            agree_button = driver.find_element(By.XPATH, "//span[text()='I agree']")
            agree_button.click()
            
            time.sleep(3)
            
            # Save account credentials
            save_account_credentials(username, password, first_name, last_name)
            
            print(f"\n✓ Account created successfully: {username}@gmail.com")
            
            # Keep browser open for a moment
            time.sleep(5)
            
            return True
            
        except TimeoutException:
            print("\n✗ Timeout waiting for account creation completion")
            print("Please try again or complete the process manually")
            return False
        
    except Exception as e:
        print(f"\n✗ Error creating account: {e}")
        return False
        
    finally:
        if driver:
            driver.quit()


def save_account_credentials(username: str, password: str, first_name: str, last_name: str):
    """Save account credentials to file."""
    credentials_dir = Path(__file__).parent.parent.parent / 'credentials'
    credentials_dir.mkdir(exist_ok=True)
    
    credentials_file = credentials_dir / f'account_{username}.json'
    
    data = {
        'email': f'{username}@gmail.com',
        'password': password,
        'first_name': first_name,
        'last_name': last_name,
        'created_at': time.strftime('%Y-%m-%d %H:%M:%S')
    }
    
    with open(credentials_file, 'w') as f:
        json.dump(data, f, indent=2)
    
    # Set secure permissions
    credentials_file.chmod(0o600)
    
    print(f"Credentials saved to: {credentials_file}")
