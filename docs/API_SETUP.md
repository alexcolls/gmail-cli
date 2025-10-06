# Gmail API Setup Guide

This guide provides detailed instructions for setting up Gmail API access for the Gmail CLI tool.

## Table of Contents

- [Prerequisites](#prerequisites)
- [Step-by-Step Setup](#step-by-step-setup)
- [OAuth Consent Screen Configuration](#oauth-consent-screen-configuration)
- [Troubleshooting](#troubleshooting)

## Prerequisites

- A Google account
- Access to [Google Cloud Console](https://console.cloud.google.com/)

## Step-by-Step Setup

### 1. Create a Google Cloud Project

1. Navigate to https://console.cloud.google.com/
2. Click on the project dropdown at the top of the page
3. Click **New Project**
4. Enter details:
   - **Project name**: `Gmail CLI` (or your preferred name)
   - **Organization**: Leave as default or select if applicable
5. Click **Create**
6. Wait for the project to be created (may take a few seconds)

### 2. Enable Gmail API

1. In the Cloud Console, ensure your new project is selected
2. Navigate to **APIs & Services > Library**
   - Or use the search bar and type "API Library"
3. Search for `Gmail API`
4. Click on **Gmail API** from the results
5. Click the **Enable** button
6. Wait for the API to be enabled

### 3. Configure OAuth Consent Screen

Before creating credentials, you must configure the OAuth consent screen:

1. Navigate to **APIs & Services > OAuth consent screen**
2. Select **External** user type (unless you have a Google Workspace account)
3. Click **Create**

#### App Information

- **App name**: `Gmail CLI` (or your preferred name)
- **User support email**: Your email address
- **App logo**: Optional
- **Application home page**: Optional
- **Application privacy policy link**: Optional
- **Application terms of service link**: Optional
- **Authorized domains**: Leave empty for testing
- **Developer contact information**: Your email address

Click **Save and Continue**

#### Scopes

1. Click **Add or Remove Scopes**
2. Filter or search for Gmail scopes and add:
   - `https://www.googleapis.com/auth/gmail.readonly`
   - `https://www.googleapis.com/auth/gmail.send`
   - `https://www.googleapis.com/auth/gmail.modify`
   - `https://www.googleapis.com/auth/gmail.labels`
   - `https://www.googleapis.com/auth/gmail.settings.basic`
3. Click **Update**
4. Click **Save and Continue**

#### Test Users (for External apps)

1. Click **Add Users**
2. Enter your Gmail address and any other accounts you want to test with
3. Click **Add**
4. Click **Save and Continue**

#### Summary

Review the configuration and click **Back to Dashboard**

### 4. Create OAuth2 Credentials

1. Navigate to **APIs & Services > Credentials**
2. Click **Create Credentials** button at the top
3. Select **OAuth client ID**
4. Configure the client:
   - **Application type**: **Desktop app**
   - **Name**: `Gmail CLI Desktop` (or your preferred name)
5. Click **Create**
6. A dialog will appear with your credentials:
   - **Client ID**: Something like `xxxxx.apps.googleusercontent.com`
   - **Client secret**: A random string
7. Click **Download JSON** (optional, for backup)
8. Click **OK**

### 5. Configure Gmail CLI

1. Open the `.env` file in the gmail-cli directory
2. Update the following variables with your credentials:

```bash
GMAIL_CLIENT_ID=your_client_id_here.apps.googleusercontent.com
GMAIL_CLIENT_SECRET=your_client_secret_here
GMAIL_REDIRECT_URI=http://localhost:8080
```

3. Save the file

## OAuth Consent Screen Configuration

### Publishing Status

- **Testing**: Your app is in testing mode, only test users can access it
- **In Production**: Required for public access (requires verification for sensitive scopes)

For personal use, **Testing** mode is sufficient. Your app will work with the test users you've added.

### Verification

If you plan to publish your app or use it with non-test users, Google will require verification for sensitive scopes like Gmail access. This process can take several weeks and requires:

- Domain verification
- Privacy policy
- Terms of service
- Explanation of data usage

For personal use, this is **not necessary**.

## Troubleshooting

### Error: "Access blocked: This app's request is invalid"

**Solution**: Make sure you've configured the OAuth consent screen and added your email as a test user.

### Error: "The OAuth client was not found"

**Solution**: 
- Verify the Client ID in your `.env` file matches the one from Google Cloud Console
- Ensure there are no extra spaces or characters
- Try creating new OAuth2 credentials

### Error: "redirect_uri_mismatch"

**Solution**:
- Ensure `GMAIL_REDIRECT_URI` in `.env` is set to `http://localhost:8080`
- In OAuth2 credentials, the redirect URI should allow `http://localhost`
- For Desktop app type, this is automatic

### Error: "This app isn't verified"

**Solution**:
- For testing, click "Advanced" then "Go to [App Name] (unsafe)"
- This is normal for apps in testing mode
- Only test users you've added can see this screen

### Token Expired or Invalid

**Solution**:
- Delete the token file from `credentials/` directory
- Re-run authentication (Option 1 in CLI)
- Tokens refresh automatically, but may need re-auth if permissions change

## Security Best Practices

1. **Never commit credentials**: `.env` file should be in `.gitignore`
2. **Rotate credentials**: Periodically create new OAuth2 clients
3. **Limit test users**: Only add emails you trust
4. **Monitor usage**: Check Google Cloud Console for API usage
5. **Revoke access**: Users can revoke access at https://myaccount.google.com/permissions

## Additional Resources

- [Gmail API Documentation](https://developers.google.com/gmail/api)
- [OAuth 2.0 for Desktop Apps](https://developers.google.com/identity/protocols/oauth2/native-app)
- [Google Cloud Console](https://console.cloud.google.com/)
- [API Usage Limits](https://developers.google.com/gmail/api/reference/quota)

---

If you encounter issues not covered here, please check the main [README](../README.md) or open an issue.
