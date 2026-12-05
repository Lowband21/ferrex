"""Ad-hoc signing for hosted simulator tests, never for a device or a release.

A hosted test runs inside its app. An unsigned app gets no entitlements, so
every Keychain call there fails with errSecMissingEntitlement (-34018). Signing
the simulator build ad hoc ("Sign to Run Locally": no certificate, team or
provisioning profile) applies the simulator-only entitlements scripts/project.py
writes for each app. Device and release builds stay CODE_SIGNING_ALLOWED=NO.
"""
import json
import subprocess

# xcodebuild settings for a hosted simulator test run.
XCODEBUILD_SETTINGS = ("CODE_SIGNING_ALLOWED=YES", "CODE_SIGN_IDENTITY=-",
                       "CODE_SIGN_STYLE=Manual", "DEVELOPMENT_TEAM=")


def verify(app, out):
    """Require an ad-hoc signature without a certificate and keep the evidence.

    The Keychain round trips in the hosted tests are what prove the entitlement
    works; the signed entitlements are recorded here, not judged.
    """
    shown = subprocess.run(["codesign", "--display", "--verbose=2", str(app)],
                           text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    details = shown.stdout + shown.stderr
    if shown.returncode or "Signature=adhoc" not in details or "Authority=" in details:
        raise SystemExit(f"{app.name} must be signed ad hoc, without a certificate, for hosted simulator tests")
    entitlements = subprocess.run(["codesign", "--display", "--entitlements", "-", "--xml", str(app)],
                                  text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    evidence = {"app": str(app), "signature": "adhoc", "certificate": False,
                "signed_entitlements": entitlements.stdout if entitlements.returncode == 0 else None}
    (out / f"simulator-signing-{app.stem}.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print(json.dumps({"simulator_signing_verified": app.name, "signature": "adhoc"}), flush=True)
