---
title: Use the server console
description: Find active streams, logs, libraries, people, backups and settings in a browser or the desktop app.
sidebar:
  order: 2
  label: Server console
---

Open the server's address in your browser, for example `http://nas:3000`, or choose **Server console** in desktop settings. Sign in with your password and any required code, or use a [linked identity provider](/operator/auth-security/#openid-connect). A direct connection link works in the native app only.

On iPhone and Android phones, **Server** shows status and checks for a web console before offering to open it. With a direct connection, the phone uses **Network → Web address**. [Set a reachable URL](/operator/configuration/#network-and-https) there for phones and [notification links](/operator/connections/#notifications). If the console is unreachable, try a browser on the server's network.

## Pages

Press **Ctrl+K** to find a page, setting, person, library, title or log line. In a browser, press **Tab** to enter a table. Use the arrow keys, **Page Up**, **Page Down**, **Home** and **End** to move between rows.

Drag the divider between panes to resize them. Double-click to reset it. Each device remembers its layout.

| Page | What you can do |
| --- | --- |
| **Overview** | See active streams, disk space, the last 24 hours and problems that need attention. |
| **Activity** | Inspect or stop a stream under **Now**. Review **History** and **Statistics**. |
| **Jobs** | Check background work, failures and scheduled tasks. |
| **Log** | Follow messages or save a **Report**. Check for private paths and account details before sharing. |
| [Libraries and Review](/operator/libraries/) | Choose folders, follow scans and correct matches. |
| [Playback markers](/operator/playback-markers/) | Check chapters, analyze openings and credits, follow progress and retry failed files. |
| [Live TV](/operator/live-tv/) | Under **Libraries**, connect a tuner or playlist, check the guide and manage recording space. |
| [Sources](/operator/sources/) | Add titles from a provider or a friend's server, and share your own. |
| [People](/operator/auth-security/) | Manage accounts, devices, browser sessions, permissions and sign-in rules. See who changed what under **Changes**. |
| [Playback](/operator/conversion/) | Test conversion hardware and set limits. |
| **Metadata** | Configure title and artwork providers, subtitle indexing and discovery. |
| [Network](/operator/direct-remote-access/) | Manage addresses, HTTPS and access away from home. |
| [Backups](/operator/backups/) | Create, download or restore an archive. |
| [Connections](/operator/connections/) | Connect media importers, send alerts and issue API keys for other programs. |
| [All settings](/operator/settings/) | Look up every setting, including its default and limits. |

## A new server

**Overview** walks you through the first account, the TMDB key and your first folders. [Add a library](/operator/libraries/) for each kind of media, [connect an importer](/operator/connections/#programs-that-bring-films-and-series) if you use one, then [connect a player](/start/).

## Libraries

Select a library to inspect its folders, change its schedule or [control a scan](/operator/libraries/#add-and-scan). See [how to move a folder](/operator/libraries/#move-or-remove-a-folder), [how to exclude files](/operator/libraries/#leave-files-out) and [why symbolic links are skipped](/operator/faq/#why-are-films-behind-symbolic-links-missing).

## A title is missing or wrong

Open **Review** to [choose another match](/operator/libraries/#correct-a-match) or see why a file could not be read.

## People and their rights

Under **People → Accounts**, choose **Add a person** for a new account. To change an existing one, select the person and choose **Change**. Check the role and libraries they may see before saving. If you can add accounts but cannot set their rights, a new viewer starts with access only to libraries you can see.

Under **They may**, each right has three choices. **As the role says** keeps the role's default. **Allow** or **Deny** sets an exception for that account. **All rights** reveals the full list. Add a reason so others can understand the decision in [Changes](/operator/auth-security/#record-of-changes).

The console asks before you leave an account, library or connection with unsaved changes. Selecting **Cancel** on the form discards the edits.

### Someone else saved first

If someone changes the same account or library while you edit, the console leaves the form open. It keeps your edits and refreshes the other fields. Review the combined result, especially rights and folders, before saving again.

## Change a setting

Select the setting's name to see where its value comes from. Review pending edits at the bottom of the page and choose **Apply**. For a locked or read-only field, check [configuration sources](/operator/configuration/#where-configuration-lives) and your account permissions.

## When something needs you

When choosing a folder, use a writable location that persists across restarts. In a container, [mount the folder](/install/#what-you-can-set) first. If a cache, artwork or conversion folder becomes unavailable on startup, **Used for now** shows the temporary location. Backups always require their configured folder. The saved path stays selected. Restore access and restart Ferrex to use it again.

Open an alert on **Overview** to find the cause and suggested action. After fixing the issue, choose **Check again**. During a connection failure, the console keeps showing its last known values. Reconnect before relying on them. Closing the console can leave a requested operation running. Check **Jobs** and [Changes](/operator/auth-security/#record-of-changes) before trying it again.

## Who may open it

Administrators and people with [delegated permissions](/operator/auth-security/#who-may-administer) see the pages and actions their account permits. In a browser, the lock in the header opens [Account security](/operator/auth-security/#two-factor-authentication). Viewers without console rights go straight to their own account settings. A browser stays signed in for 30 days after its last visit. Use **Sign out** on a shared computer.

To close a session remotely, open **People**, select the account and sign out the device or browser. The list shows the 20 most recent browser and script sessions and counts the rest. The **Sign out** button below the list ends them all.
