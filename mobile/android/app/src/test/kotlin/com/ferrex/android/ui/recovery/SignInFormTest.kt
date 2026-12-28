package com.ferrex.android.ui.recovery

import com.ferrex.android.core.auth.LoginResult
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test

class SignInFormTest {
    private val address = "https://media.example.org/api/v1/auth/oidc/player"

    @Test fun localChallengeResendsTheFirstFactorAndSwitchingMethodsDropsIt() = runTest {
        val form = SignInForm(address)
        form.entry = "secret"
        form.submit("anna") { name, password, code, provider ->
            assertEquals("anna", name)
            assertEquals("secret", password)
            assertEquals("", code)
            assertFalse(provider)
            LoginResult.Error("Code required", requiresCode = true)
        }
        assertTrue(form.challenged)
        assertFalse(form.ready("anna"))
        form.entry = "001234"
        form.submit("anna") { _, password, code, _ ->
            assertEquals("secret", password)
            assertEquals("001234", code)
            LoginResult.Error("Wrong code")
        }
        assertTrue(form.entry.isEmpty())
        form.switchMethod()
        assertFalse(form.challenged)
        form.entry = "another password"
        form.switchMethod()
        assertTrue(form.provider)
        assertTrue(form.entry.isEmpty())
        form.entry = "single-use"
        form.submit("anna") { name, password, code, provider ->
            assertTrue(provider)
            assertTrue(name.isEmpty() && password.isEmpty())
            assertEquals("single-use", code)
            LoginResult.Success(false)
        }
        assertTrue(form.entry.isEmpty())
    }

    @Test fun noUnexpectedBrowserLinks() {
        assertEquals(address, SignInForm(address).playerUrl)
        for (url in listOf(null, "file:///api/v1/auth/oidc/player", "http://id.example/api/v1/auth/oidc/player",
            "https://media.example.org/other", "$address?key=x", "$address#fragment")) {
            assertNull(SignInForm(url).playerUrl)
        }
    }
}
