---
title: "The console"
description: "Look after a Ferrex server from the desktop app or a browser: what each page is for, how settings are changed, and what to do when something needs you."
sidebar:
  order: 2
---

The console is where you look after a server: what it is doing, what it needs, and every setting. It is the same in the desktop app and in a browser.

- **Desktop.** Open your settings and choose **Server console**.
- **Browser.** Open the server's address, such as `http://nas:3000`, and sign in. Away from home, that takes a VPN or a reverse proxy in front of the server. A connection link (`ferrex://…`) does not help there, because only the apps can open one.

On the page **Network**, enter the address that works in your browser as **Web address** (`network.address`). Then the phone apps and [messages](/operator/connections/#notifications) lead to the console as well.

On a phone the browser version fits too. Rarely used pages are easier on a larger screen.

## Pages

| Page | What it is for |
| --- | --- |
| Overview | Who is watching, what the machine is doing, how full the disks are, what the server did in the last 24 hours, and what needs you. |
| Activity | Every stream with the reason it is converted, and a way to stop it. What was watched, and what it adds up to. |
| Jobs | What runs in the background, what failed and why, and what happens every day. |
| Log | What the server wrote down, as it happens. **Report** saves a text file for someone who helps you. It has no passwords or keys in it. |
| Libraries | What each library holds, its folders and the disks under them, and its scans: start, pause or stop one. Add a library, or change how it is kept up to date. |
| Review | Files without a title or with a doubtful one, files that cannot be read, and what somebody decided about them. |
| Playback, Metadata, Network | The settings of each area, and for Playback also the hardware and how your library plays on each device. |
| People | Accounts, what they may do and see, and the devices and browsers they are signed in with, and from where. |
| Backups | When they are made, what is in them, and the way back. See [Backups](/operator/backups/). |
| Connections | Programs that bring films and series, places that messages go to, and keys for other programs. See [Other programs](/operator/connections/). |
| All settings | Every setting, by section. |

Press `Ctrl K` and type a word to find a setting, a page, or something by its name. The lines between two panes can be dragged, and a double-click puts them back. Each device remembers its own.

## A new server

As long as there is no library, the Overview leads through the first steps:

1. **An account.** You have created it when you see the console.
2. **Titles and artwork.** Films and series get their titles, artwork and cast from [The Movie Database](https://www.themoviedb.org). Create a free account there, copy the API key from its settings, and add it here. The server tries it at once and says if it is refused.
3. **Films and series.** Choose the folders they are in. Folders are chosen among those that the server can see, so one that is missing in the list is not mounted or may not be read by the server. Ferrex only reads the files. If another program brings them, [connect it](/operator/connections/#programs-that-bring-films-and-series), and new ones are there within seconds.

Give films and series a library each. The names of folders and files decide how well titles are found: `Dune (2021)/Dune (2021).mkv`, and `Dark (2017)/Season 1/Dark S01E01.mkv`. Symbolic links are [not followed](/operator/faq/#why-are-films-behind-symbolic-links-missing).

## Libraries

**Notice new files at once** works right away for disks in the server. Network shares report nothing, so Ferrex looks through them every 30 seconds. Mount them before Ferrex starts. One that comes later is noticed only by the regular scan, and in a container only after you restart that. A folder that a virtual machine has from its host only reports what is changed inside the machine. **Scan regularly** finds the rest, and files that are gone.

A new library is scanned as soon as you save it. If you switch regular scans off for it, you can leave out the first one as well and start it later.

To leave something out, put an empty file named `.ignore` into its folder. With patterns in it, one in each line, only what they match is left out. A `.plexignore` works as it does for Plex. **Skip folders** under **All settings** counts for every library. If a library has the title already, it goes after the [usual time](/operator/settings/#scanningmissingkeep), and stays if you take the rule back before. Recycle bins and folders whose names begin with a dot are always left out.

**Stop** ends a scan where it is. What it has found so far stays. **Pause** keeps its place, also when the server restarts. Until it goes on, no title leaves the library, even if its file is gone.

**Start over** forgets everything Ferrex knows about the files of a library and scans it from the start. **Delete** forgets the library. Neither touches a file.

## A title is missing or wrong

**Review** lists what needs a decision: files without a title, titles that could be wrong, files that cannot be read, and titles without details or artwork. Choose one to see what its name and the file itself say, beside the titles it could be. A check stands where both agree.

**Use** takes the title that is marked. If the right one is not among them, search for it by its name, or paste its link or number from TMDB, IMDb or TVDB. The page says what a choice changes before you make it. What people watched moves along.

Scans keep what you decide, also if the database is lost. **Decided** lists it, and **Take back** asks again. Tick several files to decide about them together.

A folder that is named as the page suggests, title and year as in `The Fall (2006)`, matches without help next time.

## People and their rights

A role decides what somebody may do. Choose it under **Change**, and it says what it allows. **Administrator** allows everything.

For one person you can decide differently. Under **They may**, each right has three choices: **As the role says**, **Allow** and **Deny**. **All rights** shows those that nobody has decided about yet. Add why, so that whoever looks later knows. The details of an account show such decisions first, with who made them.

Nobody can give a right that they do not have themselves. Every change is in the [record of changes](/operator/auth-security/#record-of-changes).

If two people change the same account or library at once, whoever saves last is told so. The form then shows what the other one changed, and keeps what you typed.

## Change a setting

A change waits at the bottom of the page until you press **Apply**, so you can make several and see what they do first. Beside each setting stands where its value comes from:

| Mark | Meaning |
| --- | --- |
| Default | Nobody chose anything. |
| From NixOS | The system around the server declares it. You can still change it here. |
| Set here | Somebody chose it in the console. It survives updates and a lost database. |
| Locked | It cannot be changed here: an environment variable or `services.ferrex.locked` holds it. |
| Read only | Your account may see the settings, but not change them. |

Choose the name of a setting to see every value that could count, who changed it before, and how to write the same into a flake or a container. **Undo** takes back the latest change. **Return to** goes back to what the system or Ferrex would use.

You can only choose a folder in which the server can keep its files. It stays chosen even if the server cannot use it at a later start, for example because its disk is gone. **Used for now** then names the folder in its place. Only backups go nowhere else.

The files behind it are described in [Settings](/operator/settings/).

## When something needs you

The Overview and the sign at the top show what does not go away by itself: a folder that does not answer, a key that is refused, a disk that fills up, a backup that failed, backups that are gone, accounts that are not kept outside the database, a film that could not be converted. Each says since when, what it means and what to do. It disappears once it is solved. **Check again** looks at once.

If the server itself does not answer, the page says so and keeps showing what it knew last.

## Who may open it

Administrators, and accounts whose role or own rights let them look after a part of the server: its settings, its log and jobs, its libraries or its people. They see the pages that these allow, and only the buttons they may press. Libraries that an account may not see are not named to it. Only the log and its report are complete, so whoever may read them is trusted with everything in them.

A browser stays signed in for 30 days after its last visit. **Sign out** ends that for this browser. **People** lists the devices and browsers that somebody is signed in with, and signs out the one you choose. A script that signs in with a password leaves an entry each time it runs. So the list names the 20 browsers and scripts of an account that were here last, and counts the others. **Sign out** below the list ends them all.
