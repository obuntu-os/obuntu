import Foundation
import LocalAuthentication

/// Face ID / Touch ID / device passcode gate using LocalAuthentication.
/// Required before releasing `system-auth` (root/polkit/sudo), `usb-auth`, or `password` responses.
public enum BiometricGate {
    public static func authenticate(reason: String) async throws {
        let context = LAContext()
        context.localizedCancelTitle = "Cancel"
        var error: NSError?
        let policy: LAPolicy = .deviceOwnerAuthentication
        guard context.canEvaluatePolicy(policy, error: &error) else {
            throw error ?? NSError(
                domain: "dev.obuntu.companion",
                code: -1,
                userInfo: [NSLocalizedDescriptionKey: "Biometric or passcode authentication is not configured on this device."]
            )
        }
        try await withCheckedThrowingContinuation { (cont: CheckedContinuation<Void, Error>) in
            context.evaluatePolicy(policy, localizedReason: reason) { success, evalError in
                if success {
                    cont.resume(returning: ())
                } else {
                    cont.resume(throwing: evalError ?? NSError(
                        domain: "dev.obuntu.companion",
                        code: -2,
                        userInfo: [NSLocalizedDescriptionKey: "Authentication cancelled."]
                    ))
                }
            }
        }
    }
}
