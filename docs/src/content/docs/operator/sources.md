---
title: Add titles from a provider or a friend's server
description: Connect an on-demand provider or another Ferrex server, choose what to take into your libraries, decide who may watch it and share your own films with a friend.
sidebar:
  order: 4.7
  label: Sources and sharing
---

A source is somebody else's system that has films and series to play.

| Kind | What you need |
| --- | --- |
| Provider | The address, user name and password of an on-demand service that speaks the Xtream Codes protocol. Many people run [Dispatcharr](https://github.com/Dispatcharr/Dispatcharr) in between, which speaks it as well. |
| Friend's server | An invitation from the owner of another Ferrex server. |

Ferrex brings no sources and recommends none. Until you connect one, everything stays as it is. Connect only what you may use.

Players talk to your server alone. It signs in to the source, fetches the video and passes it on. So nobody needs another account, and everybody's history stays on your server. It also means that a film from elsewhere comes in over your connection and goes out again to whoever watches away from home.

## Connect a provider

1. Open the [console](/operator/console/) and choose **Sources → Connect a provider**.
2. Enter the **Address**, the **User name** and the **Password**. You can also paste the whole link that your provider gave you.
3. Choose **Try**. Ferrex signs in and says how many streams the login allows at once.
4. Give it a **Name** and choose **Connect**. People see this name when something plays from there.

Ferrex looks through the catalogue right away and then once a day. This adds nothing to your libraries yet.

If other apps use the same login, enter a smaller number under **Most streams at once**. Ferrex then leaves the rest to them. Every screen needs a stream of its own, also those of a [watch party](/start/watch-parties/).

## Choose what to take

Open **Rules** and choose **Add a rule** for films or for series. A rule says where new titles go and which ones it takes: from all sections or some, in which languages, and with which smallest picture. The preview tells how many titles that would be, and how many of them you have already. Nothing happens before you save.

To decide about a single title, open **Catalogue** and select it.

- **Take it** adds it even if no rule wants it. A rule for its kind has to say which library it goes to. Set it to **Only what I pick** if you want to choose every title yourself.
- **Leave it out** keeps it away, whatever the rules say.

A title that you have already gets another source and no second entry. Your own file plays first. When you add your own copy of a title later, it joins the entry that is there, and everybody goes on where they were.

Titles leave your libraries when no rule takes them any more or the source stops listing them. What people have watched stays known, and a title that comes back is the same one for everybody. If a source suddenly lists less than half of what it had, Ferrex keeps the titles for now, because that is more often a fault.

If you delete a library, the rules that put titles there go with it.

### Keep them apart from your own

Once a source is connected, you can [add a library](/operator/libraries/#add-and-scan) without a folder. Let the rules put titles there, and choose under [People](/operator/auth-security/) who sees it.

### When it is not clear which title it is

Ferrex takes a title in by itself only if its name, its year and the number that the source gives for it agree with TMDB. Look at the others in the catalogue under **Need a decision**. Select one, choose **Choose its title** and pick the right one. You can search by name or paste a TMDB or IMDb link.

If a title is in your libraries under a wrong name, choose **It is another title**. Everybody's place in it moves along.

## Decide who may watch

Who sees a title depends on its [library](/operator/auth-security/), as with your own files. To keep a source to some accounts, open it and choose **Only these accounts** under **Who may watch**. Others still see its titles and read why they cannot play them.

An Xtream account can also supply [Live TV](/operator/live-tv/). Enable the channels under **Libraries → Live TV**. Both uses share the login, the provider’s connection limit and **Who may watch**. You can restrict live access further and choose who can see local recordings in Live TV. Recording libraries cannot take on-demand titles. Recordings stay off shares, including after you add them to another library.

## Share with a friend's server

Your friend looks after their own server, and you after yours. You decide what they may use, and they decide which of their people may watch it. Sharing goes one way. If your friend wants to share with you as well, they invite you in turn.

Before you begin, turn on [direct remote access](/operator/direct-remote-access/) and check that your server can be reached from outside.

1. Choose **Sources → Shared → Share with a friend**. Name the share and choose libraries, collections or single titles. You can also leave out single titles of a library.
2. Set the limits: how many streams at once, how many different people, the largest picture and the last day.
3. Send the invitation to your friend privately. It works once, within a week, and nobody can see it again.
4. When they have used it, both of you see six digits. Compare them on the phone. Only if they are the same is nobody in between, so choose **Let it in** then and not before.

If you have got an invitation, choose **Sources → Use an invitation** and paste it. After your friend has let you in, the server is a source like any other: nothing gets into your libraries before you choose it. With **Change** you can give it another name, or use fewer streams than your friend allows.

If their server gets another address later, ask for a new invitation and use it in the same way. It renews the connection, and everything that you have chosen stays.

- Only files on your own server can be shared, and never from a private library. What comes from another source or was recorded from television is not yours to pass on.
- You see what was watched and when, by names that the other server made up. It never tells you who they are, and your friend never learns where your files are.
- Switch a share off to stop it for a while. **End it** is for good: running films stop at once, and your titles leave the other server's libraries. If you share again later, send a new invitation. It goes on with the choices that your friend had made.

## What viewers notice

A title from elsewhere looks like any other one, also in Search, Connections, collections and channels. The player's information panel names its source.

If a title has several sources, people can choose one in the player. Ferrex remembers that for their account. Another cut of a film keeps a place of its own.

When a source does not answer, its titles stay in the lists and say why they cannot play. If another source has the same cut in at least the same quality, that one steps in, and the player says so. Ferrex never plays another cut or a smaller picture without asking. Your own films are not affected by any of this.

Two things need the whole file on your server and are left out for titles from elsewhere: buttons that skip openings and credits, and offline copies.

## When something is wrong

**Overview** says when a source has trouble or another server waits for an answer.

| What it says | What to do |
| --- | --- |
| It does not answer | Check the address and whether the other system is running. Ferrex tries again by itself. If a friend's server has moved, ask for a new invitation. |
| It does not accept its sign-in | Choose **Change** and enter the user name and password again. This also happens after you restore a backup on another machine, because [backups](/operator/backups/) hold no key for these logins. |
| Every stream is in use | Wait until somebody stops, or ask the provider for more streams. |
| The access has ended | Renew the login with the provider, or ask your friend for a new invitation. |
| Titles wait for a library | Add a rule for their kind. |

To take a source out, open it and choose **Disconnect**. Its titles leave your libraries. What people have watched stays known.
