package com.ferrex.android.core.browse

enum class PhoneShellDestination(val label: String) {
    Home("Home"),
    Libraries("Libraries"),
    Search("Search"),
    Collections("Collections"),
    Channels("Channels"),
    AccountServer("Account"),
}

enum class AuthenticatedDetailBackDestination {
    Home,
    Search,
    MovieGrid,
    SeriesGrid,
}
