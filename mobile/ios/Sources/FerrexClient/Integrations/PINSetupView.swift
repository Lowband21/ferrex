import SwiftUI
import FerrexDesign
import FerrexFoundation

struct PINSetupView: View {
    let model: PINSetupModel
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @State private var password = ""
    @State private var code = ""
    @State private var provider = false
    @State private var pin = ""
    @State private var confirmation = ""

    private var feedback: FerrexFeedback? {
        if let problem = model.problem { return FerrexFeedback("PIN & device trust", problem) }
        guard case .status(let status) = model.step, let result = status.outcome else { return nil }
        return FerrexFeedback(result.message, kind: result == .succeeded || result == .pending ? .toast : .alert)
    }

    var body: some View {
        FerrexForm {
            Section {
                LabeledContent("Server", value: SessionServerLabel.text(for: model.grant.server))
                Text("A PIN lets you sign in to watch on this phone. Managing your account and approving a TV require a full sign-in.")
                    .font(.callout)
            }
            if let profile = model.profile {
                Section {
                    Text("PIN sign-in is on for \(profile.username).")
                    Button("Forget PIN sign-in", role: .destructive) { model.forget() }
                        .disabled(model.busy)
                } footer: {
                    Text("Removes this sign-in option from this phone. Your account PIN stays on the server.")
                }
            }
            switch model.step {
            case .checking:
                ProgressView("Checking this phone…")
            case .password:
                Section {
                    if let url = model.playerSignInURL {
                        Toggle("Use provider", isOn: $provider)
                            .toggleStyle(.ferrex)
                            .onChange(of: provider) { _, _ in clear() }
                        if provider { Link("Sign in as the same person in a browser", destination: url) }
                    }
                    if !provider {
                        SecureField("Current password", text: $password).textContentType(.password)
                    }
                    SecureField(provider ? "Player code" : "Authenticator or recovery code, if enabled", text: $code)
                        .textContentType(.oneTimeCode)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .submitLabel(.go)
                        .onSubmit(remember)
                    Button("Remember this phone", action: remember)
                        .disabled(provider ? code.isEmpty : password.isEmpty)
                } header: {
                    Text("Verify your sign-in")
                } footer: {
                    Text("This signs you in again with this phone’s public key. The server can then verify the phone for PIN sign-in and TV approval.")
                }
            case .remembering, .verifyingLogin:
                ProgressView("Verifying your sign-in…")
            case .status(let status):
                enrollment(status)
                    .disabled(model.busy)
            case .recovery(let missingReceipt):
                Button(missingReceipt ? "Check current phone" : "Check status") {
                    model.check(currentPhoneOnly: missingReceipt)
                }
            }
        }
        .ferrexFeedback(feedback)
        .privacySensitive()
        .ferrexPageTitle("PIN & device trust")
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                if model.busy { ProgressView().accessibilityLabel("Checking with the server") }
            }
            ToolbarItem(placement: .cancellationAction) {
                Button(model.busy ? "Cancel" : "Close") {
                    clear()
                    model.cancel()
                    dismiss()
                }
            }
        }
        .onChange(of: scenePhase) { _, phase in if phase != .active { clear() } }
        .onChange(of: model.step) { _, _ in clear() }
        .onDisappear { clear() }
    }

    @ViewBuilder private func enrollment(_ status: NativeEnrollmentStatus) -> some View {
        if status.locked {
            Section("PIN attempts are locked") {
                if let until = status.lockedUntil { Text("Try again after \(until.formatted()).") }
                Button("Refresh status") { model.check() }
            }
        } else if status.outcome == .pending {
            Button("Check result") { model.check() }
        } else if status.trusted && status.account_has_pin {
            Section {
                Label("The server trusts this phone", systemImage: "checkmark.shield")
                if model.profile == nil {
                    Button("Turn on PIN sign-in") { model.enable() }
                }
            } footer: {
                Text("You can now review a new TV request from Account. PIN sign-in saves your username on this phone, even after you sign out.")
            }
        } else {
            Section {
                SecureField(status.account_has_pin ? "Account PIN" : "New PIN", text: $pin)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .keyboardType(!status.account_has_pin && status.pin_policy.require_numeric ? .numberPad : .default)
                if !status.account_has_pin {
                    SecureField("Confirm new PIN", text: $confirmation)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .keyboardType(status.pin_policy.require_numeric ? .numberPad : .default)
                }
                Button(status.account_has_pin ? "Verify PIN and trust this phone" : "Create account PIN and trust this phone") {
                    let supplied = pin
                    let repeated = confirmation
                    clear()
                    model.submit(pin: supplied, confirmation: repeated)
                }
                .disabled(pin.isEmpty || (!status.account_has_pin && confirmation.isEmpty))
            } header: {
                Text(status.account_has_pin ? "Verify your existing PIN" : "Create your account PIN")
            } footer: {
                if status.account_has_pin {
                    Text("Attempts remaining: \(status.remaining_attempts)")
                } else {
                    let policy = status.pin_policy
                    Text("Use \(policy.min_length)–\(policy.max_length) \(policy.require_numeric ? "digits" : "characters"). This sets the PIN for your account on the server.")
                }
            }
        }
    }

    private func remember() {
        let value = code.trimmingCharacters(in: .whitespacesAndNewlines)
        guard provider ? !value.isEmpty : !password.isEmpty else { return }
        let proof: NativeSignInCode? = provider ? .provider(value) : value.isEmpty ? nil : .authenticator(value)
        let supplied = provider ? "" : password
        clear()
        model.remember(password: supplied, code: proof)
    }

    private func clear() {
        password = ""
        code = ""
        pin = ""
        confirmation = ""
    }
}
