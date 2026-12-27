# Security

Please report security problems in private:
[open a draft advisory](https://github.com/alexcolls/gmail-cli/security/advisories/new). Do not open
a public issue, and do not include real messages or sign-ins.

Only the latest release gets fixes.

## What to expect from the program

- It talks only to Google: `accounts.google.com`, `oauth2.googleapis.com`, `gmail.googleapis.com`,
  `imap.gmail.com` and `smtp.gmail.com`, always encrypted.
- Sign-ins are in the system keyring. Without one, they are in files that only your user can read.
  Other programs that run as your user can read either of them.
- Text from messages is cleaned before it is shown, so that it cannot control the terminal.
- Attachments are saved only in the folder you name, and never replace a file.

## If you lose your computer

End the access from any other one:

- Signed in with Google or a personal app: <https://myaccount.google.com/connections>
- App password: <https://myaccount.google.com/apppasswords>
