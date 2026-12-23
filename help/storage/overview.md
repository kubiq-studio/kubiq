---
id: storage-overview
title: Storage
summary: Storage mode — browse a project's object stores and file servers (S3 and compatible stores, Azure Blob Storage, SFTP), and upload, download, open and link their files.
keywords: [storage, s3, bucket, azure, blob, container, sftp, object, upload, download, presigned link, connection, read-only]
context: [rail.storage, panel.kubiq.store.listing]
targets: [ui.rail.mode.storage]
order: 10
status: current
related: [workbench-modes, workbench-rail, db-overview]
---

**Storage** on the rail holds a project's storage connections: S3 and the stores that speak its API,
Azure Blob Storage, and SFTP servers. The **Storage** section of the explorer lists them, and a folder
opens as a listing tab in the centre. Storage is off until a project asks for it: open the project's
settings, go to **General**, and light the **Storage** tile under **Modes**.

## The parts

| Part | What it does |
|---|---|
| **+** (**Add connection**) in the explorer header | Opens the project's settings on **Storage**, where the connection form is |
| The tree | Connections, then their roots (buckets, containers, or `/`), then folders; each level loads when first opened |
| A root or folder row | Double-click to open its listing tab |
| The listing tab | The entries of one folder: **Name**, **Size**, **Modified**, **Type**, folders first |
| **Back**, **Up**, the path | Walk the folders; a press on a part of the path goes there |
| The filter | A prefix: the store lists only the names that start with it |
| **Load more** | The next page, while the store has more |
| **Upload**, **Download**, **Open**, **New folder**, **Delete**, **Get link**, **Refresh** | The listing tab's toolbar |
| The transfer strip | One row for each upload or download in progress, with **Cancel** |
| **Read-only** | Marks a connection that cannot write. Its tabs show no write controls |

Right-click a row in the tree for its menu: **Open**, **New folder**, **Refresh**, **Copy path** and
**Connection settings**.

## What you can do here

- Add a connection: in the project's settings, **Storage**, **Add connection**. Pick the driver, fill
  in its fields and choose how it signs in: a secret (keys, a SAS, a password), an SSH profile, a
  Kubiq connection from **Connectors** (Microsoft Entra, or a named Azure CLI sign-in), the machine's own credentials, or none. **Test** tries it
  without saving it. A new connection is read-only until you clear **Read-only**.
- Upload a project file: **Upload** opens the file picker; the files go into the folder on screen.
- Download: select objects and press **Download**, then pick a project folder.
- Open an object: **Open** downloads a copy into `.kubiq-tmp/` and opens it in the IDE.
- Share an object: **Get link** makes a link that expires after 15 minutes, 1 hour or 1 day, and
  puts it on the clipboard. Only stores that make links offer it.

## When something goes wrong

- **A connection needs consent.** A Kubiq connection that has not granted access to storage shows
  **Grant consent**. It opens the sign-in page in the browser.
- **A secret is missing.** Secrets are never saved with the project, only on this machine. Type them
  again in the connection form.
- **A write is refused.** The connection is read-only, or the store does not write.
