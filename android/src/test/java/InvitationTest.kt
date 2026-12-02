package dev.omp.lan

import org.junit.Assert.*
import org.junit.Test

class InvitationTest {
    @Test
    fun challengeStaysOutOfOrigin() {
        assertEquals(
            "https://192.168.1.5:8443" to "test",
            invitation("https://192.168.1.5:8443/#pair=test"),
        )
        assertEquals("https://host" to null, invitation("https://host:443"))
    }

    @Test
    fun refusesUnsafeAddresses() {
        for (link in
            listOf(
                "http://host",
                "https://user@host",
                "https://host/?pair=test",
                "https://host/#pair=",
                "https://host/v1",
            )) {
            assertThrows(IllegalArgumentException::class.java) { invitation(link) }
        }
    }
}
