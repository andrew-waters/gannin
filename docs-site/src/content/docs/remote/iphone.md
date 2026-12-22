---
title: Control sessions from your iPhone
description: Answer Claude's questions and permission prompts, see each session's pull requests, start and post PR reviews, start work or a plan on your issues, send a prompt, stop a session or switch its mode from your iPhone, over your local network.
sidebar:
  order: 1
---

Gannin Remote is an iPhone app that shows the Claude Code sessions running on your Mac and lets you decide what they are waiting on: answer a question, allow or deny a permission prompt, start Claude's review of a pull request your review is asked on, post a finished PR review, send a message, stop a session, switch it between Attended and Unattended, or finish it. It talks to your Mac directly over your local network. Nothing goes through a Gannin server.

## What it does

- Lists your Mac's sessions in two tabs, Work and Reviews, with the ones that need you first, and under each session its review or its pull request's state. Reviews splits into Reviews and Awaiting author, as the Mac's session grid does: a review moves to Awaiting author once its latest result is posted. Each tab has a badge counting its sessions that need you, so you see one waiting in the other tab. With only one kind of session there are no tabs. Reviewers a session starts aren't listed on their own: those a work session starts, by Review in its activity or by pair review, report back to it, and a PR review's specialists, such as Duplication, add to the review's result shown on its entry. One shows only while a prompt of its own needs you.
- Shows the start of Claude's last reply in each session. Tap it to read the whole reply.
- Shows a permission prompt with the tool and the whole command, so you can read what you are allowing, and the prompt's own choices, such as Yes and Yes, and don't ask again. Deny tells Claude no and waits for what you say next, so the prompt's own No isn't shown again beside it. A command cut short for the phone says so.
- Answers Claude's questions with their options, or an answer of your own.
- Lists every prompt and question waiting on you, from every session on the Mac, in one place to answer them. See [Needs you](#needs-you).
- Shows each session's pull requests as your Mac last read them: open, draft, merged or closed, the review decision, how its checks are doing, and whether it conflicts with its base branch.
- Lists the pull requests your review is asked on under Reviews, and starts Claude's review of one. See [Start a review asked of you](#start-a-review-asked-of-you).
- Lists your open pull requests and where each stands, as the Inbox's Your pull requests does on the Mac. See [Your pull requests](#your-pull-requests).
- Lists the open issues assigned to you, as the Inbox's Your issues does on the Mac, and starts Work on This or Plan This on one. See [Your issues](#your-issues).
- Shows a PR review's result (what Claude would do, merge risk, effort and how many findings) and whether it is on GitHub yet, and posts it. See [Post a review](#post-a-review).
- Asks a PR review's Claude to review the pull request again, as Review Again does on the Mac. See [Review again](#review-again).
- Sends a message to a session, interrupts it, and switches it between Attended and Unattended.
- Finishes a session when the Mac would offer to. See [Finish a session](#finish-a-session).
- On a wide screen, such as a foldable iPhone opened out or a large iPhone turned sideways, shows your Macs, a Mac's sessions and the open session side by side. Folding, unfolding or turning the phone keeps the Mac and session you have open.

It does not approve plans, start sessions other than reviews asked of you and work or plans on your issues, show diffs, or let you edit a finding's text or write comments of your own. For those, use Gannin on your Mac.

## Needs you

The hand button at the top of a Mac's sessions opens Needs you: every session on that Mac waiting on you, from both Work and Reviews, each with its permission prompt or question. Its badge counts them. Allow, deny or answer each one there, as on the session's own screen. A session leaves the list once your Mac reports it has moved on. Tap a session's name to open it, for its last reply, its pull requests or its other controls.

## Start a review asked of you

The Reviews tab ends with Reviews asked of you: the pull requests your Mac found asking for your review, as in its menu bar and on Agents. It's as up to date as the Mac's last check, which Your reviews and PRs in Settings › Sync on the Mac sets. Requests you dismissed on the Mac aren't listed, nor are pull requests that already have a review you haven't finished: that review is under Reviews or Awaiting author.

Choose Review beside one. Your Mac starts Claude's review of it as Review with Claude does there: in the project whose harness covers the repository, with the workflow its review routing picks. The review opens on the phone once your Mac lists it, and it gets a tab on the Mac, which isn't brought to the front. If you finished a review of that pull request before, that review is resumed instead, with its earlier result: choose [Review Again](#review-again) in it to have Claude look at the pull request as it is now.

A pull request no project covers says so in place of Review: set its project up in the org's Settings on the Mac. Touch and hold a request to open it on GitHub.

## Your pull requests

The pull request button at the top of a Mac's sessions opens Your pull requests: the list the Inbox shows under Your pull requests on that Mac, in the same order. Those with changes asked for come first, then those with failing checks, then the rest, least recently updated first. Each shows where it stands in the Inbox's words (such as Changes requested, Approved, Stale or Waiting on a reviewer), how its checks are doing and when it was last updated. Tap one to open it on GitHub.

It leaves out what the Inbox does: pull requests you've hidden, repositories and people the org's settings exclude, and drafts while Exclude drafts is on. It covers each org or account a window on your Mac has shown since Gannin opened, grouped by org when there's more than one, and is as up to date as the Mac's workload. A pull request's checks are as fresh as the Mac has them: the Inbox reads them again while it's open on the Mac.

## Your issues

The issue button beside it opens Your issues: the open issues assigned to you, as the Inbox lists them under Your issues on that Mac, in the same order. Those in progress on the org's board come first, then the rest, longest in their status first. Each shows its status, how long it has had it and when it last moved. Touch and hold one to open it on GitHub.

Each issue has two buttons:

- **Work on This** starts a Claude Code session on the issue, as Work on This does on the Mac: in the project whose harness covers the issue's repositories, with its brief, the team's default prompts and the workflow its routing picks, and in a sandbox when the Mac would put it in one. Where the Mac would ask whether to record the session in the harness, the phone asks instead: Commit to Harness commits its brief and session.json there before Claude starts. To pick other prompts or skills, or run a sandboxed session on the Mac itself, start it on the Mac.
- **Plan This** starts a planning session about the issue, as Plan This does on the Mac, in the project covering its repository, with the team's default planning prompts. Claude reads the issue first. To give it documents, links or a prompt of your own, start it on the Mac.

The session opens on the phone once your Mac lists it, and it gets a tab on the Mac, which isn't brought to the front. An issue that already has a session shows Open Session or Open Plan instead, which opens it and starts Claude in it if it isn't running. An issue no project covers says so in place of the buttons: set its project up in the org's Settings on the Mac.

It covers each org or account whose issues a window on your Mac has loaded since Gannin opened, such as by showing its Inbox, grouped by org when there's more than one, and is as up to date as the Mac's copy of them.

## Post a review

Once a PR review has finished, its session on the phone has a Review section with Post Review.

1. Choose Post Review. Your Mac reads the pull request from GitHub again and shows what posting would send: the summary, the findings that go as inline comments, those that go in the review's text, those left out because the pull request already says much the same, and the threads it resolves. Comments you wrote on the Mac go too.
2. Pick Comment, Approve or Request Changes. It starts on what Claude would do, or on Comment when the review is older than the pull request's latest commits. On your own pull request only Comment is offered, as GitHub takes nothing else.
3. Swipe a finding to dismiss it, or swipe a dismissed one to bring it back. This is the same as Dismiss in the review's tab on the Mac.
4. Choose Post to GitHub, then confirm. The review is posted under your GitHub account, as from Post Review on the Mac, and recorded in the harness if Record it in the harness is on there.

If a commit is pushed between the preview and your confirmation, or someone comments with what one of the findings says, nothing is posted: the phone says the review changed and shows it again, with that finding now left out. Other comments don't stop it, as on the Mac. A review you have already posted with the same kind and text isn't posted twice. A review with more findings than fit on the phone has to be posted from the Mac.

## Review again

A PR review's Review section has Review Again, which does what it does on the Mac: Claude fetches the pull request and reviews it afresh, with the team's learnings that cover it now. Use it once the author has pushed or answered. It's available while Claude is waiting for you, and when Claude isn't running in the review, which your Mac then resumes; not while Claude is working or waiting on a prompt. The new result replaces the old one, and Post Review posts it once it's in.

## Finish a session

At the bottom of a session on the phone is the same way to finish it as on the Mac, when the Mac would offer one:

| Session | Choice | What it does |
| --- | --- | --- |
| All its pull requests are merged or closed, or nothing has happened in it for three days | Finish and Clean Up | Stops Claude and its helpers, removes the session's worktrees with anything not pushed in them, marks it finished in the harness and forgets it. |
| A PR review | Finish Review | Ends the reviewer and its specialists, and keeps the review in Agents › Reviews on the Mac, to read again or resume. |
| A plan | End Plan | Stops Claude and keeps the plan on Rituals › Planning as Finished. |

Each asks you to confirm first. Your Mac checks again before it does anything: if the session was finished on the Mac meanwhile, a pull request has reopened, or a quiet session has become active, nothing is finished and the phone says so. A finished review or ended plan leaves the phone's list, with the specialist reviewers and other helpers it started, however it was finished; it is still on the Mac.

## What you need

- Gannin on your Mac and Gannin Remote on your iPhone, on the same Wi-Fi network. Away from it, a Mac you reach over a VPN you run works too, once you give the phone its address. See [Reach your Mac over a VPN](#reach-your-mac-over-a-vpn).
- A passcode set on the iPhone. The app asks for Face ID or the passcode when it opens, and again after it has been away for a minute.

## Pair your iPhone with your Mac

1. On your Mac, open Settings › Remote and turn on Allow iPhones to control sessions.
2. Choose Pair a Phone. Gannin shows a code and the same code as text. It works once, for two minutes.
3. On your iPhone, open Gannin Remote, choose Add a Mac, and scan the code. To type it instead, pick your Mac from the list and enter the code.
4. Gannin on the Mac asks "Pair" followed by the phone's name. Choose Pair only for a phone you just set up yourself. Don't Pair is the default button.

You pair once. After that the phone reconnects by itself whenever it is on the same network, and the app opens on the Mac you last had open. Unlocking it after a minute away comes back to the session you had open too. You can pair several Macs with one phone, and several phones with one Mac.

Each device has its own key, and pairing ties the two together. If you reinstall Gannin Remote, or reset the key Gannin keeps in your Mac's keychain, the pairing is lost and you pair again.

## Reach your Mac over a VPN

On the same Wi-Fi, the phone finds your Mac by itself. Over a VPN from a mobile network it can't, and the Mac shows as Not on this network, so give the phone its address:

1. Pair the phone at home first, on the same network as the Mac.
2. On the Mac, note the Port in Settings › Remote (52417 unless you changed it).
3. On the phone, swipe right on the Mac in the list of Macs, or touch and hold it, and choose Address. Enter the name or IP address your VPN gives the Mac and the port, and choose Save.

The Mac's row then says By address. The phone still finds the Mac by itself whenever it's on the same network, and uses the address otherwise. The connection is checked against the Mac's key either way, so an address that leads somewhere else fails rather than connecting.

## Lose a phone

Open Settings › Remote on your Mac and choose Revoke beside the phone. It is disconnected at once and cannot reach your sessions again unless you pair it again.

A paired phone can approve commands that run as you, so treat it like your logged-in Mac.

## Limits

- **No push notifications.** After you leave the app it stays connected only as long as iOS lets it finish its work, which iOS decides (usually around half a minute). Then it disconnects, and it reconnects as soon as you come back. So you only see "Needs you" while the app is open, or just after you leave it. Keep it open, or check the Mac's own notifications.
- **Your Mac has to be awake** and on the network. Gannin does not keep it awake.
- A prompt you answer on the Mac first is refused on the phone with a message, so a late tap never lands on a different prompt.
- Switching to Unattended is refused when Claude Code's auto mode isn't available for the session, as on the Mac.
- Your pull requests lists up to 100.
- Your issues lists up to 50.
- The phone shows up to 60 sessions, with those needing you first, within a 256 KB update budget. Large prompts can reduce that number; a session whose question or options cannot fit is available on the Mac.

## Troubleshooting

| What you see | What to do |
| --- | --- |
| "Can't look for Macs" | Allow Local Network for Gannin Remote in the iPhone's Settings. |
| "Can't find your Mac on this network" | Check both are on the same Wi-Fi and that Allow iPhones to control sessions is on, then pull down on the list of Macs to look again. Over a VPN, give the Mac an address: see [Reach your Mac over a VPN](#reach-your-mac-over-a-vpn). |
| Stuck on Connecting by address | Check the VPN is connected on the phone, that the address is the Mac's on the VPN, and that the port matches Settings › Remote on the Mac. |
| "That code has expired or been used" | A code works once, for two minutes. On the Mac, close the window and choose Pair a Phone again. |
| "That code isn't right" | Check what you typed. The attempt used up the code, so start again on the Mac. |
| "That isn't the Mac whose code you scanned" | Another Mac answered. Scan the code from the Mac you meant, or check which network you are on. |
| "The Mac didn't prove it knows the code" | Something between the phone and the Mac interfered, or the code was wrong. Use your own network and start again. |
| "The Mac declined" | You chose Don't Pair on the Mac. |
| "Runs a different version of Gannin" | Update Gannin on whichever of the Mac and the iPhone is older. |
| "The review changed since you looked" | A commit was pushed, someone commented with what one of the findings says, or a finding was dismissed on the Mac. Read the review again, then post. |
| "The Mac didn't answer in time" after Post to GitHub | The review may have gone anyway. Check the session's Review section, which says whether it is on GitHub, before posting again. |
| "The Mac didn't answer in time" after finishing | The session may be finished anyway. If it has left the list of sessions, it was. |
| "That session can't be finished that way now" | The session changed on the Mac since the phone showed it. Look at it again; the phone shows how it can be finished now, if at all. |
| "Claude was stopped, but the worktrees couldn't be removed" | Claude was stopped but the session is kept. Check its worktree on the Mac (a file held open, or a server that can't be reached), then finish it again. |
| "Your review isn't asked for on that pull request any more" | The request was withdrawn on GitHub, dismissed on the Mac, or reviewed meanwhile. The list updates after the Mac's next check. |
| "Claude is busy with this review, or waiting on a prompt" after Review Again | Claude started on something since the phone last showed the review. Answer its prompt, or wait until it's your turn, then try again. |
| "No project on the Mac covers that repository" | On the Mac, add the repository to a project's harness in the org's Settings, then try again. |
| "Set a passcode on this iPhone" | The app needs a passcode to unlock. Set one in the iPhone's Settings. |
