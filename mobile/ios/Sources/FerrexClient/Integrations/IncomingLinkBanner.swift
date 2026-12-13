import SwiftUI

struct IncomingLinkBanner: View {
    let links: IncomingLinks

    @ViewBuilder var body: some View {
        if let notice = links.notice {
            HStack(alignment: .top, spacing: 12) {
                if notice == .opening { ProgressView() }
                VStack(alignment: .leading, spacing: 8) {
                    Text(notice.message).font(.callout)
                    if notice == .connection {
                        Button("Review connection") { links.reviewConnection() }
                            .buttonStyle(.bordered)
                    }
                }
                Spacer(minLength: 4)
                Button { links.cancel() } label: {
                    Image(systemName: "xmark.circle.fill")
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("Dismiss link")
            }
            .padding()
            .background(.regularMaterial)
            .accessibilityElement(children: .contain)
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
