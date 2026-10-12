package com.ferrex.android.core.home

/** Display data only. Details availability never grants or removes a Play capability. */
enum class ContinueDetailsAvailability { Available, Unavailable }

/** Keep the actual service subtitle separate from locally projected availability copy. */
data class HomeContinueCaption(
    val detailsAvailability: ContinueDetailsAvailability,
    val subtitle: String? = null,
)
