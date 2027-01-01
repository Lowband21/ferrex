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

1. Open the [console](/operator/console/), choose **Sources** and then **Connect it** under **A provider**. If there are sources or shares already, choose **Add** instead.
2. Enter the **Address**, the **User name** and the **Password**. If your provider gave you one long link, paste it as the address. Ferrex takes the other two out of it.
3. Choose **Try it**. Ferrex signs in and says what the provider has and how many streams the login allows at once.
4. Check its **Name** and choose **Connect**. People see this name when something plays from there.

Ferrex looks through the catalogue right away and then once a day. This adds nothing to your libraries yet.

If other apps use the same login, enter a smaller number under **Streams at once**. Ferrex then leaves the rest to them. Every screen needs a stream of its own, also those of a [watch party](/start/watch-parties/).

## Choose what comes in

A new source shows its sections as soon as Ferrex has found them. Tick those you want, say which library they go to and in which languages you want them, and choose **Take them in**. You do not have to wait for the end of the first look.

This makes a rule, which also counts for everything that the source adds later. Open **Rules** to change it or to add another one. A rule is for films or for series. It says which sections it takes, which languages and which smallest picture. With every change you see how many titles come in and how many leave, and their posters. Nothing happens before you choose **Apply**.

Open **Catalogue** to see what becomes of every title. It says whether a title is in your libraries, why it stays out, or whether it needs you.

- Select a title to read more. **Always take it** adds it even if no rule wants it, and **Leave it out** keeps it away, whatever the rules say. **As the rules say** undoes your choice.
- Tick several titles to decide about all of them at once. To take every film of a section, show that section, tick a film and choose **Choose all**.
- If you want to choose every title yourself, you need no rule. Say which library the titles go to when you take the first ones.

A title that you have already gets another source and no second entry. Your own file plays first. When you add your own copy of a title later, it joins the entry that is there, and everybody goes on where they were.

Titles leave your libraries when no rule takes them any more or the source stops listing them. What people have watched stays known, and a title that comes back is the same one for everybody. If a source suddenly lists less than half of what it had, Ferrex keeps the titles for now, because that is more often a fault.

If you delete a library, the rules that put titles there go with it.

### Keep them apart from your own

Once a source is connected, you can [add a library](/operator/libraries/#add-and-scan) without a folder. Let the rules put titles there, and choose under [People](/operator/auth-security/) who sees it.

### When it is not clear which title it is

Ferrex takes a title in by itself only if its name, its year and the number that the source gives for it agree with TMDB. The others wait under **Review → From sources**, each beside the titles that it could be. Compare the year, the length and the story, and choose the right one. If it is not among them, search by name or paste a TMDB or IMDb link.

If a title is in your libraries under a wrong name, select it in the catalogue and choose **Compare it**. Everybody's place in it moves along.

## Decide who may watch

Who sees a title depends on its [library](/operator/auth-security/), as with your own files. To keep a source to some accounts, open **Who may watch** there and choose **Only these people**. Others still see its titles and read why they cannot play them.

An Xtream account can also supply [Live TV](/operator/live-tv/). Enable the channels under **Libraries → Live TV**. Both uses share the login, the provider’s connection limit and **Who may watch**. You can restrict live access further and choose who can see local recordings in Live TV. Recording libraries cannot take on-demand titles. Recordings stay off shares, including after you add them to another library.

## Share with a friend's server

Your friend looks after their own server, and you after yours. You decide what they may use, and they decide which of their people may watch it. Sharing goes one way. If your friend wants to share with you as well, they invite you in turn.

Before you begin, turn on [direct remote access](/operator/direct-remote-access/) and check that your server can be reached from outside.

1. Choose **Sources** and then **Share with a friend**. If there are sources or shares already, choose **Share** beside **Shared with** instead. Enter who it is for and choose libraries, collections or single titles. You can also leave out single titles of a library. The page shows what your friend will see.
2. Set the limits: how many streams at once, how many different people, the largest picture and the last day.
3. Choose **Make the invitation** and send the link to your friend privately. It works once, within a week, and nobody can see it again.
4. When they have used it, both of you see six digits. Compare them on the phone. Only if they are the same is nobody in between, so let your friend in then and not before.

If you have got an invitation, choose **Sources → Use the invitation** and paste it. If there are sources or shares already, choose **Add → Friend's server** instead. After your friend has let you in, the server is a source like any other: nothing gets into your libraries before you choose it. With **Change** you can give it another name, or use fewer streams than your friend allows.

If their server gets another address later, ask for a new invitation and use it in the same way. It renews the connection, and everything that you have chosen stays.

- Only files on your own server can be shared, and never from a private library. What comes from another source or was recorded from television is not yours to pass on.
- You see what was watched and when, by names that the other server made up. It never tells you who they are, and your friend never learns where your files are.
- If as many people have watched as you allow, choose **Free the place** beside one of them to make room for another.
- Switch a share off to stop it for a while. **End it** is for good: nothing more leaves your server, and your titles leave the other server's libraries. A film that is running stops once its player has used up what it has loaded. To share again later, choose **Invite again**. It goes on with the choices that your friend had made.

## What viewers notice

A title from elsewhere looks like any other one, also in Search, Connections, collections and channels. The facts on its page name the source, such as **From North TV**, and so does the player's information panel. [More about that line](/start/playback/#where-a-title-plays-from)

If a title has several sources, people can choose one in the player. Ferrex remembers that for their account. Another cut of a film keeps a place of its own.

When a source does not answer, its titles stay in the lists, and their pages say so. If another source has the same cut in at least the same quality, that one steps in, and the player says so. Ferrex never plays another cut or a smaller picture without asking. Your own films are not affected by any of this.

Two things need the whole file on your server and are left out for titles from elsewhere: buttons that skip openings and credits, and offline copies.

## When something is wrong

**Overview** says when a source has trouble or another server waits for an answer. The page of the source says what is wrong, since when, and how many titles wait for it.

| What it says | What to do |
| --- | --- |
| It does not answer | Check the address and whether the other system is running. Ferrex asks again every few minutes, and catches up with the catalogue once it is back. If a friend's server has moved, ask for a new invitation. |
| It refuses the user name and the password | Enter the new password there and choose **Try and save**. This also happens after you restore a backup on another machine, because [backups](/operator/backups/) hold no key for these logins. |
| Every stream that it allows is in use | Wait until somebody stops, or ask the provider for more streams. |
| The access to it has ended | Renew the login with the provider, or ask your friend for a new invitation. |

If a single film does not play and the others do, its file at the source is broken. Tell your provider or your friend, or choose **Leave it out** in the catalogue.

Switch a source off to stop it for a while. To take it out, choose **Disconnect**. Its titles leave your libraries. What people have watched stays known.
