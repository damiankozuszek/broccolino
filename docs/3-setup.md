# 3. Set it up and add people

Everything here is done in the browser: click your picture in the top right corner and choose **Administration**.

<img src="img/administration.png" width="800" alt="The administration page: users, mail, appearance and the backup server">

### Mail

With mail the server sends invitations itself, and people who forget their password manage without you. Without mail you pass
the links on yourself, so this is not required.

Choose **Set up** next to “Mail” and enter the data of a mailbox. Your mail provider lists them as “SMTP settings”:

| Field | Example |
|---|---|
| Mail server (SMTP) | `smtp.example.com` |
| Encryption and port | TLS 465 or STARTTLS 587 |
| Login and password | usually the whole e-mail address; some providers want a separate “app password” |
| Sender | `files@example.com` |
| Panel address in links | the address people use, e.g. `https://files.example.com` |

The server first sends you a test message and saves the settings only when that worked.

### People

1. Choose **Add user**, enter the name and e-mail, and how much space the person may use.
2. The person opens the link from the message, or from you, and sets a password. The link works for 7 days.

Each person has their own files. Nobody else sees them, not even an administrator, until they are [shared](using.md#sharing).

### Your name, logo and colours

A company, school or association can replace the broccoli with its own look. Choose **Change** next to “Appearance”:

<img src="img/appearance.png" width="600" alt="The window with the company name, logo, icon and colours">

1. Enter the **name**. It replaces “Broccolino” on the page and in e-mails.
2. Choose a **logo**. PNG with a transparent background or SVG looks best. The icon is made from it, and you can choose another one.
3. Click one of the ready **colours** or choose your own. The page behind the window changes at once, so you see the result.
4. **Save.** Everyone gets the new look, also in the program on their computers.

<img src="img/own-look.png" width="800" alt="The same panel with the name, logo and colours of a company">

“Restore the original look” brings the broccoli back.

### Your picture

Everyone starts with a little drawn person. To change it, click it, choose **Account and devices** and **Change picture**: take another drawing or your own
photograph.

---

[← 2. Reach it from anywhere](2-internet.md) · [All steps](../README.md#get-started) · [4. Install the program on computers →](4-computers.md)
