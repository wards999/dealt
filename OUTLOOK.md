# Connecting Outlook

The app leads you through these steps too: **Settings**, **Add Outlook**.

For a personal account (outlook.com, hotmail.com, live.com). Microsoft lets only
registered apps read mail. If the app already offers **Sign in with Microsoft**, it has
an application ID and you can skip all of this.

These steps follow Microsoft's pages as of December 2026; names may differ slightly.

## 1. Get a place to register the app

Microsoft no longer lets a personal account register an app by itself. A free Azure
account gives you a "directory" to do it in.

1. Open <https://azure.microsoft.com/free> and start the free account. Sign in with
   the Outlook account whose mail you want to read.
2. Microsoft asks for a phone number and probably a card. It says the card is not
   charged, apart from a temporary hold of about $1 to check it. **Do not switch to
   pay-as-you-go**, now or when the 30 days end.

Registering an app costs nothing. What Microsoft does not say clearly is whether the
registration can still be changed once the 30 days are over. If it stops working then,
the way out is forwarding Outlook mail to Gmail.

## 2. Register the app

1. Open <https://entra.microsoft.com> and sign in with the same account.
2. Choose **Entra ID**, then **App registrations**, then **New registration**.
3. Name: `My mail app`, or anything else.
4. **Supported account types**: choose **Personal accounts only**.
5. Leave the redirect address empty for now and press **Register**.
6. On the **Overview** page, copy the **Application (client) ID**. It looks like
   `12345678-1234-1234-1234-123456789abc`. It is not a password.

## 3. Allow it to sign in from this computer

1. In the same app, choose **Authentication**, then **Add Redirect URI** (it may be
   called **Add a platform**).
2. Choose **Mobile and desktop applications**.
3. Under **Custom redirect URIs** type exactly `http://localhost` and press
   **Configure**.

Do not create a client secret. A desktop app does not use one.

## 4. Sign in

The last step of **Settings**, **Add Outlook**. Your browser opens; sign in there and
accept. The app asks to read, change and send your mail, to see and change your
categories, and to know your name and address. It keeps the ID once it works.

| What you see | What to do |
| --- | --- |
| The browser says the redirect address does not match | Step 3: it must be `http://localhost`, under **Mobile and desktop applications** |
| "Application with identifier … was not found", or not meant for personal accounts | Check the ID, and that **Personal accounts only** was chosen. A new registration can take a few minutes |
| Something about "public client" | Under **Authentication**, **Settings**, turn on **Allow public client flows** |

To take the permission back, remove the app at <https://account.live.com/consent/Manage>.

## One ID for everybody

An application ID is not a secret and works for every personal account. To let other
people sign in without these steps, put it in `SHARED_ID` in `core/src/outlook.rs` and
build the app again. The registration belongs to whoever made it: if it is deleted,
nobody who uses that ID can sign in any more.
