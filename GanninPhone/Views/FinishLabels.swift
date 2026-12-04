import GanninRemote

/// What the phone says about finishing a session, in the Mac's own words for each kind.
extension RemoteFinish {
    /// Finish and Clean Up removes worktrees, with anything in them not pushed.
    var removesWorktrees: Bool { self == .merged || self == .stale }

    var buttonTitle: String {
        switch self {
        case .merged, .stale: "Finish and Clean Up…"
        case .review: "Finish Review…"
        case .plan: "End Plan…"
        }
    }

    /// Why it's offered, under the button.
    var reason: String {
        switch self {
        case .merged: "Every pull request from this session is merged or closed, so its worktrees can go."
        case .stale: "Nothing's happened in this session for over three days. Finish it to remove its worktrees, or leave it be."
        case .review: "Ends the reviewer and keeps the review in your history on the Mac."
        case .plan: "Stops Claude and keeps the plan on the Mac."
        }
    }

    var question: String {
        switch self {
        case .merged, .stale: "Finish this session?"
        case .review: "Finish this review?"
        case .plan: "End this plan?"
        }
    }

    var confirmTitle: String {
        switch self {
        case .merged, .stale: "Finish and Remove Worktrees"
        case .review: "Finish Review"
        case .plan: "End Plan"
        }
    }

    var consequences: String {
        switch self {
        case .merged, .stale:
            "Claude and any helpers are stopped, the session's worktrees are removed with anything not pushed in them, it's marked finished in the harness if it's recorded there, and Gannin forgets the session."
        case .review:
            "The reviewer is ended and its checkout removed. The review, your decisions and comments stay in Agents › Reviews on the Mac, to read again or resume."
        case .plan:
            "Claude is stopped and the session closes. The plan stays on Rituals › Planning on the Mac as Finished, with its tasks and decisions."
        }
    }
}
