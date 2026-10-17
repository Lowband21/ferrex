package com.ferrex.android.ui.collections

import com.ferrex.android.core.browse.LibraryBrowseSelection
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

/** Only bounded editor values: no catalogue, credentials or executable authority. */
internal fun encodeCollectionSelection(value: LibraryBrowseSelection): String = Json.encodeToString(value)
internal fun decodeCollectionSelection(value: String): LibraryBrowseSelection? =
    if(value.length > 32768) null else runCatching { Json.decodeFromString<LibraryBrowseSelection>(value).canonical() }.getOrNull()
