import SwiftUI
import FerrexDesign

struct IncomingLinkFeedback: ViewModifier {
    let links: IncomingLinks

    func body(content: Content) -> some View {
        content.ferrexFeedback(links.notice.map(feedback))
    }

    private func feedback(_ notice: IncomingLinks.Notice) -> FerrexFeedback {
        switch notice {
        case .connection:
            FerrexFeedback("Server connection", notice.message, kind: .warningToast,
                           action: FerrexStatusAction("Review connection") { links.reviewConnection() },
                           onDismiss: { links.cancel() })
        case .needsLogin, .waiting, .opening:
            FerrexFeedback(notice.message, kind: .toast,
                           action: FerrexStatusAction("Cancel link") { links.cancel() })
        case .busy:
            FerrexFeedback(notice.message, kind: .warningToast)
        default:
            FerrexFeedback("Can’t open link", notice.message, kind: links.playing() ? .warningToast : .alert,
                           onDismiss: { links.cancel() })
        }
    }
}

private extension IncomingLinks.Notice {
    var message: String {
        switch self {
        case .invalid: "This Ferrex link is invalid or unsupported."
        case .expired: "The link expired. Open a new link to continue."
        case .busy: "Finish the current action and open the link again."
        case .connection: "A Ferrex link offers a server connection. Check it before connecting."
        case .needsLogin: "Sign in to the matching server to open this link."
        case .needsPassword: "Sign in with your password and open the TV link again."
        case .wrongServer: "This link belongs to another server."
        case .blocked, .missing: "This item is unavailable to this account."
        case .waiting: "Your Ferrex link is waiting for the current activity to finish."
        case .opening: "Checking access to the linked item…"
        case .unavailable: "Ferrex couldn’t open this link. Check the connection and try again."
        }
    }
}
