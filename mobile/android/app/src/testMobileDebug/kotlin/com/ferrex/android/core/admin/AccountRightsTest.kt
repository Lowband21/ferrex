package com.ferrex.android.core.admin

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** The server's own rules about who may do what. The account pages offer something by them, and nothing else. */
class AccountRightsTest {
    private val everyone = AdminRole("1", "user", permissions = listOf("libraries:read", "media:stream"))
    private val administrator = AdminRole("2", "admin", permissions = listOf("users:manage_roles"))
    private val scanner = AdminRole("3", "scanner", permissions = listOf("libraries:scan"))
    private val manager = AdminRole("4", "manager",
        permissions = listOf("users:read", "users:create", "users:update", "users:delete", "users:manage_roles"))
    private val offered = listOf(everyone, administrator, scanner, manager)

    private fun account(id: String, vararg roles: AdminRole, alone: Map<String, Boolean> = emptyMap()) =
        AdminPermissions(id, roles.toList(), roles.flatMap { it.permissions }.associateWith { true } + alone)

    private val anna = account("anna", everyone, manager)
    private val clara = account("clara", everyone, administrator)
    private val ben = account("ben", everyone)

    /** The roles that [this] account may give to that one, or take away. */
    private fun AdminPermissions.turns(account: AdminPermissions?) = offered.filter { mayTurn(it, account) }.map { it.name }

    @Test fun onlyTheRoleMakesAnAdministrator() {
        assertFalse("all rights over accounts are not enough", anna.admin)
        assertFalse(anna.hasAny(AdminRights.SERVER))
        assertTrue(account("anna", everyone, scanner).hasAny(AdminRights.SERVER))
        val limited = account("clara", administrator, alone = mapOf("libraries:scan" to false))
        assertTrue("nothing is denied to an administrator", limited.has("libraries:scan"))
        assertFalse("where no right is named, only administrators get through", anna.hasAny(emptyList()))
        assertTrue(clara.hasAny(emptyList()))
    }

    @Test fun nobodyGivesWhatTheyDoNotHave() {
        assertEquals(listOf("user", "manager"), anna.turns(ben))
        assertEquals("they may take away what they could not give", listOf("user", "scanner", "manager"),
            anna.turns(account("ben", everyone, scanner)))
        assertEquals("a role changes nothing where the account has its rights already", listOf("user", "scanner", "manager"),
            anna.turns(account("ben", everyone, alone = mapOf("libraries:scan" to true))))
        assertEquals("whoever adds accounts may add ordinary ones", listOf("user", "manager"), account("anna", manager).turns(null))
        assertEquals(offered.map { it.name }, clara.turns(null))
    }

    @Test fun onlyAdministratorsTouchAdministrators() {
        assertFalse(anna.mayTouch(clara))
        assertEquals(emptyList<String>(), anna.turns(clara))
        assertTrue(clara.mayTouch(account("dora", administrator)))
        assertEquals(offered.map { it.name }, clara.turns(account("dora", administrator)))
    }

    @Test fun nobodyTakesARoleFromThemselves() {
        assertEquals("scanner is not theirs to give", emptyList<String>(), anna.turns(anna))
        assertEquals("administrators can only add one", listOf("scanner", "manager"), clara.turns(clara))
    }
}
