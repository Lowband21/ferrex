---
title: Connect other programs
description: Ask Ferrex to check new files after an import, give a dashboard an API key or send alerts when a backup fails.
sidebar:
  order: 11
  label: Connections
---

Sign in to the [server console](/operator/console/) as an administrator and open **Connections**. Use **Programs** for incoming media, [Keys](#keys) for dashboards and [Messages](#notifications) for alerts.

## Programs that bring films and series

Choose **Programs → Connect one**. A connected program can tell Ferrex when it finishes a download or replaces, renames or deletes a file. Ferrex checks the affected folders on disk. Scheduled scans still run.

### By Ferrex

1. Choose **By Ferrex**. Enter the program's [address](#which-address) and its API key. Choose **Look** to check compatibility without saving.
2. Check **Folders**. If the program sees `/films` and Ferrex sees `/media/Films`, enter `/media/Films` for that folder.
3. Choose **Connect**. Ferrex registers a webhook, an address for the program to send updates to. Leave **It finds Ferrex at** empty unless [the program cannot reach Ferrex](#if-a-program-cannot-reach-ferrex).

Ferrex uses the program's title IDs during a scan. [Review conflicting matches](/operator/libraries/#how-ferrex-chooses-a-title) in the console. A match you confirmed takes priority.

Use **Try** to check an existing connection. Ferrex repairs a missing webhook automatically. If the program stops responding for ten minutes or rejects its key, the console reports it. **Disconnect** removes the webhook or tells you what to remove yourself.

### By hand

Use this option for scripts or when **Look** reports an incompatible program.

1. Choose **By hand**, enter a name and choose **Make the address**. Copy it before choosing **Done**. The address includes a secret and is shown only once.
2. Paste it into the program’s webhook settings. Choose **POST**. Include the full path of the finished file or folder in the message. See [payload examples](/reference/connections/#receive-file-changes).
3. Send a test and check **Last news**. After the next import, look for the title in the library.

**New address** invalidates the old one immediately. After **Disconnect**, remove the address from the program too.

### Folders that are in no library

[Add a library](/operator/libraries/) for the folder or choose **Leave it out**. Ferrex checks connected programs again when you add a library or change its folders. If Ferrex reports an unknown path, enter the folder name as seen by the server.

### Which address

Both programs must reach each other. For automatic setup, Ferrex can also suggest the [configured web address](/operator/configuration/#network-and-https). In a container, `localhost` points to that container. On a shared Docker network, try service names like `http://film-finder:8080` for the other program and `http://ferrex:3000` for **It finds Ferrex at**. Otherwise use a reachable host name or LAN address. Check firewalls and proxies that require an interactive sign-in.

### If a program cannot reach Ferrex

When you choose **Connect**, the program sends a test to Ferrex. Ferrex has it try each address of this server that it knows. If none of them works, the console lists them with what the program says about each.

Under **It finds Ferrex at**, enter an address of the Ferrex server that works from where the program runs. In the same home network, that is its LAN address with the port, such as `http://192.168.1.5:3000`. Then choose **Connect** again.

| What the program says | What to do |
| --- | --- |
| It does not know the name | Use the LAN address. Containers often cannot look up names from a VPN or a router. |
| The connection is refused | Check the port. In a container, `localhost` is the container itself. |
| Nothing, or that it took too long | Check the firewall, and that both are in the same network. |
| No secure connection is possible | It does not trust the certificate. Use `http://` at home, or a certificate that it knows. |

## Keys

1. Choose **Keys → Make a key** and name the program.
2. Choose **Look** for a dashboard. Use **Look and scan** if it also controls scans. Reserve **Everything** for trusted administration tools.
3. Choose **Make the key**. Copy it into the program’s secret store before choosing **Done**. Ferrex keeps only its hash.

### What to ask

Test a dashboard with `GET /api/v1/admin/health`. Send the key in `X-Api-Key`. See [allowed requests and examples](/reference/connections/#give-a-program-its-own-key). Dashboard, scan and administration keys cannot play media. To stream music, enable the [read-only Music connection](/operator/music-and-anime/#connect-music-assistant) and make a separate key for one library. **Everything** allows backup downloads, which can expose passwords and keys. It cannot change accounts or sign-in rules.

### Who stands behind a key

Use a separate key for each program. Select a key to check its last use, or choose **Revoke** to stop it. A key stops working when its creator loses administrator access. [Changes](/operator/auth-security/#record-of-changes) records actions under the key's name. [Keys configured without an owner](#a-key-of-your-own) use the first administrator.

## Notifications

To hear when a backup fails, choose **Messages → Add a place**, name the destination and select **A backup failed** under **It hears when**. Other choices include problems, recoveries, new devices and new titles outside private libraries.

Set [**Network → Web address**](/operator/configuration/#network-and-https) to include a link to the relevant console page in alerts. New title notifications have no link.

Enter a destination below. Choose **Send a test**, check it arrives, then **Save**. Alerts can contain account, device and library details. Keep the destination private.

If delivery fails, open the destination to check its error and pending messages. Ferrex retries for up to a day. Enter the final address because Ferrex does not follow redirects.

### ntfy

Subscribe to a topic and enter its full URL. Anyone who knows a public topic can read it. For a protected topic, enter a username and password or put an access token in the password field alone.

### Discord

Copy a webhook URL from **Channel settings → Integrations → Webhooks**.

### Email

Enter the SMTP server and port, such as `mail.example.org:587` or `mail.example.org:465`. Delivery requires encryption. Your provider may require an app password.

### Webhook

Enter the destination for a JSON POST. See the [message format and authentication](/reference/connections/#send-a-notification).

### Certificates of your own

Add your private certificate authority to the server's trust store. In a container, `SSL_CERT_FILE` can point to the certificate bundle.

## The file

Ferrex stores these connections in `connections.toml` in the [server folder](/operator/server-folder/). Keep the file and [its backups](/operator/backups/#keep-them-safe) private. They can include passwords, keys and webhook addresses. See [file examples](/reference/connections/#edit-the-file) for configuration outside the console.

### A key of your own

To provision a key with a script, follow the [manual key example](/reference/connections/#provision-a-key). Without `made_by`, the key acts for the first administrator. Remove the whole entry to revoke it.

### If an entry has a mistake

Check the line indicated by the console. Ferrex keeps the last working version of a bad entry across restarts and applies other valid edits. If the entire file is unreadable, all previous entries stay active and the console cannot change them. Correct `connections.toml` and verify the result under **Connections**. Leave `.connections-in-use.toml` to the server.
