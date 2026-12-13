import FerrexFoundation

extension NativePINFailure {
    var message: String {
        switch self {
        case .invalidPIN: return "Enter your PIN."
        case .confirmation: return "Enter the same PIN in both fields."
        case .length(let min, let max): return "Use \(min) to \(max) characters."
        case .numeric: return "Use digits from 0 to 9."
        case .repeated: return "Avoid repeating the same digit in a row."
        case .sequential: return "Avoid a rising or falling sequence."
        case .expired: return "That challenge expired. Start again."
        case .locked, .refused(423), .refused(429): return "Too many attempts. Wait before trying again or sign in with your password."
        case .refused(401): return "The PIN was not accepted. Check it or use your password."
        case .passwordRequired, .refused(403), .refused(404):
            return "Sign in with your password and check PIN setup in Account."
        case .unavailable: return "The server did not answer. Check your connection."
        case .unconfirmed: return "The server may have received the PIN proof. Check its status before trying again."
        case .missingReceipt: return "The server no longer has that attempt. Check this phone’s current status."
        case .stale: return "Your sign-in changed. Start again."
        case .invalidResponse, .refused: return "The server couldn’t confirm this request. Use your password or try again later."
        }
    }
}

extension NativeEnrollmentOutcome {
    var message: String {
        switch self {
        case .pending: return "Waiting for the result. Check again before entering another PIN."
        case .invalidPIN: return "The PIN was not accepted."
        case .locked: return "PIN attempts are temporarily locked."
        case .changed: return "The account’s PIN settings changed. Check the current requirements."
        case .expired: return "That attempt expired."
        case .invalidProof: return "The server could not verify this phone."
        case .succeeded: return "The server verified this phone."
        }
    }
}
