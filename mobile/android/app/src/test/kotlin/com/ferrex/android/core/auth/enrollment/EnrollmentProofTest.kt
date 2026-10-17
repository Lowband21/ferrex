package com.ferrex.android.core.auth.enrollment

import com.google.crypto.tink.subtle.Ed25519Sign
import com.google.crypto.tink.subtle.Ed25519Verify
import org.junit.Assert.*
import org.junit.Test
import java.util.Base64

class EnrollmentProofTest {
    @Test fun matchesDesktopRustArgon2PhcVector() {
        // ferrex-player-auth derivation, independently evaluated with Rust argon2 0.5.3.
        assertEquals("\$argon2id\$v=19\$m=65536,t=3,p=1\$AAECAwQFBgcICQoLDA0ODw\$8YYMWPSVmHpyJ5RaMSrYPXIgwcO4NdiXmZYwkNdjjys",
            EnrollmentProof.derive("2580".toCharArray(), ByteArray(16) { it.toByte() }))
    }
    @Test fun variableLengthNonceIsSignedCompletelyInExistingPinTranscript() {
        val nonce = ByteArray(139) { it.toByte() }
        val bytes = EnrollmentProof.transcript("00000000-0000-0000-0000-000000000001", Base64.getEncoder().encodeToString(nonce), "00000000-0000-0000-0000-000000000002")
        assertEquals(13 + 16 + 139 + 16, bytes.size)
        assertArrayEquals(nonce, bytes.copyOfRange(29, 168))
        val pair = Ed25519Sign.KeyPair.newKeyPair(); val signature = Ed25519Sign(pair.privateKey).sign(bytes)
        Ed25519Verify(pair.publicKey).verify(signature, bytes)
        bytes[167] = (bytes[167].toInt() xor 1).toByte()
        assertThrows(java.security.GeneralSecurityException::class.java) { Ed25519Verify(pair.publicKey).verify(signature, bytes) }
    }
}
