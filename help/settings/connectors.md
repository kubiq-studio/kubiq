---
id: settings-connectors
title: Connectors
summary: The Connectors section — your GitHub and GitLab identities, and registering an application to sign in with.
keywords: [connector, github, gitlab, gitea, azure devops, atlassian, google, oauth, device code, certificate, identity, token]
order: 60
status: current
related: [settings, how-to-sign-in-a-connector, agents-accounts]
---

A connector is you, signed in at a code host or workspace provider: GitHub, GitLab, Gitea, Azure
DevOps, Atlassian or Google Workspace, in the cloud or on your own install. Kubiq uses it to list the
repositories you clone and to reach issues and pull requests. Several connectors for one provider are
ordinary, such as a work identity and a personal one. This is not the account a harness signs in as;
see [Accounts](agents-accounts).

## The parts

| Part | What it does |
|---|---|
| **Connect…** | Opens the connect dialog; its steps are in [Sign in a connector](how-to-sign-in-a-connector) |
| **Provider**, **Instance** | In that dialog: which service, and the base URL of a self-managed install; empty means the provider's own cloud. For an Azure DevOps token, type the URL of your organization, such as `https://dev.azure.com/contoso` |
| **How** | **Paste a token** (needs no registered application), **Device code** (you type a code Kubiq shows) or **Browser login** (the browser opens); only the ways that work for that provider are offered |
| **Application** | Which registered application Kubiq signs in through: **Default** where this build ships one, one of your registrations, or **Another instance…** |
| **Name** | What to call the identity; you can rename it later |
| A connection row | Its name, the account it is, where it lives (**cloud** or the install's URL), a chip reading `valid`, `expired`, `unknown` or `missing`, and `pinned` when you trusted that server's certificate |
| **Check** | Re-reads the stored token's expiry; a connection says `valid` when it has not expired, not that it will work |
| Rename and disconnect buttons | Rename the connection, or disconnect it after a confirm, which removes its stored token |
| **Trusted certificates** | Servers whose certificate you vouched for, each with **Forget** |
| **App registration…** | Registers an application you made at a provider: **Name**, **Provider**, **URL**, **Client id**, an optional **Client secret**, and the **Callback URL** to copy to the provider; its rows have **Edit**. The page of a registration has **Delete**, **Check** and **Clear secret** |

## What you can do here

- Add an identity step by step: [Sign in a connector](how-to-sign-in-a-connector).
- Use one to fetch a repository: pick **Clone a project…** from the **Open a project** chevron in
  the [title bar](workbench-titlebar), then pick the connector in the clone dialog. [Clone a project](how-to-clone-a-project) has the steps.
- Sign in to a company's own GitLab or Azure DevOps Server: choose **Paste a token**, or register
  an application there first and use **Browser login**.

## When something goes wrong

- **The dialog says This server's certificate did not validate.** Compare the details shown with
  what you expect, then press **Trust this certificate** or **Cancel**. The choice applies to that
  server for every connection on it; remove it later with **Forget**.
- **An Azure DevOps token is refused.** Check that **Instance** holds the URL of your organization,
  and that the token was made in that organization and has not expired.
- **GitHub browser login needs a client secret.** Register your GitHub application with **App
  registration…**, add its client secret, and give GitHub the **Callback URL** shown there.
- **My private GitHub repositories are not listed.** Press **Check again** on the row of the
  connection. A GitHub App reaches private repositories only where it is installed: press **Open
  GitHub**, install the App on your account or organization, and choose the repositories. Give the App the
  permissions **Contents**, **Issues** and **Pull requests**. For an OAuth App, an owner of the
  organization must approve the application.
- **GitHub says Device Flow must be enabled.** Turn on **Enable Device Flow** in the settings of your
  GitHub application, or use **Browser login**.
- **Browser login needs an application.** On a self-managed install, register one with **App
  registration…** and pick it under **Application**, or paste a token instead.
- **The browser does not open.** The dialog shows the link to open yourself and keeps waiting.
- **Disconnecting kept my certificate.** Trust belongs to the server, so **Forget** is separate.
- **Is my registration correct?** Press **Check** on its page. It asks the provider about the values in
  the form, before you save them.
- **The secret field is empty when I edit.** A stored secret is never shown. Leave the field empty to
  keep it, or press **Clear secret** to delete it.
- **Deleting a registration did not break my connections.** Each keeps the application it was made
  with; only new sign-ins under it are gone. A browser login through a GitHub App is the exception: it
  needs the client secret of the registration, and stops after 8 hours.
- **A connection says expired.** Disconnect it and connect again.
