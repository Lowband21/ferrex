import SwiftUI
import FerrexDesign
import FerrexFoundation

struct TVApprovalView: View {
    let approval: NativeTVApproval
    let setup: @MainActor () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var code: String

    init(approval: NativeTVApproval, setup: @escaping @MainActor () -> Void) {
        self.approval = approval
        self.setup = setup
        _code = State(initialValue: approval.suggestedCode?.value ?? "")
    }

    var body: some View {
        FerrexForm {
            Section {
                LabeledContent("Server", value: SessionServerLabel.text(for: approval.grant.server))
            }
            switch approval.step {
            case .input:
                Section {
                    TextField("8-character code", text: $code)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.characters)
                        .keyboardType(.asciiCapable)
                        .submitLabel(.go)
                        .onSubmit(load)
                        .font(.body.monospaced())
                    Button(approval.retrySeconds > 0 ? "Check again in \(approval.retrySeconds) seconds" : "Review TV", action: load)
                        .disabled(code.isEmpty || approval.retrySeconds > 0)
                } header: {
                    Text("Code on your TV")
                } footer: {
                    Text("Review the request before allowing the TV to sign in. Only use a code shown on a TV you control.")
                }
            case .loading: ProgressView("Checking the TV request…")
            case .review:
                if let details = approval.details {
                    Section {
                        LabeledContent("Account", value: details.account)
                        LabeledContent("TV name", value: details.device)
                        LabeledContent("Platform", value: AccountDevicePresenter.platformName(details.platform))
                        LabeledContent("TV code", value: details.code.value)
                            .font(.body.monospaced())
                        Text(details.remembered ? "The TV asks to be remembered on your account." :
                            "The TV is requesting sign-in without being remembered.")
                    } header: {
                        Text("Check the account and match the code on your TV")
                    } footer: {
                        Text("The TV supplies its own name. Approve only if you started this request. Expires in \(approval.remainingSeconds) seconds.")
                    }
                    Section {
                        Button("Approve TV sign-in") { approval.decide(approve: true) }
                        Button("Deny request", role: .destructive) { approval.decide(approve: false) }
                    }
                }
            case .submitting: ProgressView("Sending your decision…")
            case .checking: ProgressView("Checking the result…")
            case .unknown:
                Section {
                    Text("The server may have received your decision. Check its status without sending it again.")
                    Button("Check result") { approval.checkDecision() }
                        .disabled(approval.retrySeconds > 0)
                }
            case .approved:
                Label("Approved. Continue on your TV.", systemImage: "checkmark.circle")
            case .denied:
                Label("TV sign-in denied.", systemImage: "xmark.circle")
            case .expired:
                Text("This TV request expired. Start with a new code on your TV.")
            case .unconfirmed:
                Text("The result could not be confirmed before the request expired. Check the TV and your active sessions.")
            case .ended:
                Text("This request ended. Get a new code to try again.")
            case .closed: EmptyView()
            }
        }
        .ferrexFeedback(approval.failure.map { failure in
            if failure == .denied {
                return FerrexFeedback(failure.message, "After setup, start a new TV review from Account.",
                                      action: FerrexStatusAction("Set up PIN & device trust", perform: setup))
            }
            return FerrexFeedback("Sign in to a TV", failure.message,
                                  kind: failure == .invalidCode ? .warningToast : .alert)
        })
        .privacySensitive()
        .ferrexPageTitle("Sign in to a TV")
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Close") {
                    approval.cancel()
                    dismiss()
                }
            }
        }
        .task {
            while !Task.isCancelled {
                approval.tick()
                do { try await Task.sleep(for: .seconds(1)) } catch { return }
            }
        }
        .onDisappear { code = "" }
    }

    private func load() {
        guard approval.retrySeconds == 0 else { return }
        approval.requestReview(code)
        if approval.step == .loading { code = "" }
    }
}

private extension NativeTVFailure {
    var message: String {
        switch self {
        case .invalidCode: return "Enter the eight letters and numbers shown on your TV."
        case .wrongServer: return "This request belongs to another server."
        case .unsupported: return "This server doesn’t support TV approval."
        case .invalidClock: return "Check your phone’s date and time."
        case .invalidResponse: return "The TV request could not be verified."
        case .unavailable: return "The server could not confirm the request."
        case .denied: return "This phone isn’t authorized. Check device trust and your account permissions."
        case .conflict: return "The request changed. Check the TV for a new code."
        case .notFound: return "The code is unavailable or has expired."
        case .passwordRequired: return "Sign in again with your password."
        case .rateLimited: return "Too many requests. Wait before trying again."
        case .invalidRequest: return "The server could not accept this request."
        }
    }
}
