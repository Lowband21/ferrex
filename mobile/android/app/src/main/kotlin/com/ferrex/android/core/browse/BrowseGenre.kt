package com.ferrex.android.core.browse

import com.ferrex.android.core.library.LibraryKind
import java.util.Locale

/** Source-correlated with ferrex-model/filter_types.rs UiGenre; these are names, not live facets. */
internal enum class BrowseGenre(val apiName: String) {
    Action("Action"), Adventure("Adventure"), Animation("Animation"), Comedy("Comedy"), Crime("Crime"),
    Documentary("Documentary"), Drama("Drama"), Family("Family"), Fantasy("Fantasy"), History("History"),
    Horror("Horror"), Music("Music"), Mystery("Mystery"), Romance("Romance"), ScienceFiction("Science Fiction"),
    Thriller("Thriller"), War("War"), Western("Western"), ActionAdventure("Action & Adventure"), Kids("Kids"),
    News("News"), Reality("Reality"), SciFiFantasy("Sci-Fi & Fantasy"), Soap("Soap"), Talk("Talk"), WarPolitics("War & Politics");

    val queryName get() = apiName.lowercase(Locale.ROOT)

    companion object {
        fun forKind(kind: LibraryKind?) = when (kind) {
            LibraryKind.Movies -> listOf(Action, Adventure, Animation, Comedy, Crime, Documentary, Drama, Family,
                Fantasy, History, Horror, Music, Mystery, Romance, ScienceFiction, Thriller, War, Western)
            LibraryKind.Series -> listOf(ActionAdventure, Animation, Comedy, Crime, Documentary, Drama, Family,
                Kids, Mystery, News, Reality, SciFiFantasy, Soap, Talk, WarPolitics, Western)
            else -> emptyList()
        }
    }
}
