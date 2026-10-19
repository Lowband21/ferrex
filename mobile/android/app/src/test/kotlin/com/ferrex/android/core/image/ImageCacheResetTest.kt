package com.ferrex.android.core.image

import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.library.CacheClearReadback
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test
import java.util.UUID

class ImageCacheResetTest {
    private val scope = ServerCacheScope.from("http://ferrex.local", "user-1")

    @Test
    fun scopedClearerInvalidatesManifestMetadataAndImageLoaderState() {
        val manifest = FakeImageCacheClearer()
        val invalidations = ScopedImageLoaderInvalidations()
        val loader = FakeScopedImageLoaderClearer(invalidations)
        val clearer = ScopedImageCacheClearer(manifest, loader)
        val key = ImageRequestKey(UUID(0L, 1L).toString(), BrowseImageCategory.Poster)

        clearer.clearSelectedImages(scope, listOf(key))
        clearer.clearAllImages(scope)

        assertEquals(listOf(scope to listOf(key)), manifest.selectedClears)
        assertEquals(listOf(scope), manifest.allClears)
        assertEquals(listOf(scope, scope), loader.loaderClears)
        assertEquals(2L, invalidations.generationFor(scope))
        assertEquals(mapOf(scope.directoryName to 2L), invalidations.generations.value)
    }

    @Test
    fun failedManifestReadbackSurvivesTheLoaderInvalidationWrapper() {
        val manifest = FakeImageCacheClearer().apply { fail = true }
        val invalidations = ScopedImageLoaderInvalidations()
        val clearer = ScopedImageCacheClearer(manifest, FakeScopedImageLoaderClearer(invalidations))
        val selected = clearer.clearSelectedImages(scope, emptyList())
        val all = clearer.clearAllImages(scope)
        assertFalse(selected.complete)
        assertFalse(all.complete)
        assertEquals(1, selected.remainingTargets)
        assertEquals(1, all.remainingTargets)
        assertEquals(2L, invalidations.generationFor(scope))
    }

    private class FakeImageCacheClearer : ImageCacheClearer {
        val selectedClears = mutableListOf<Pair<ServerCacheScope, List<ImageRequestKey>>>()
        val allClears = mutableListOf<ServerCacheScope>()
        var fail = false

        override fun clearSelectedImages(scope: ServerCacheScope, keys: Collection<ImageRequestKey>): CacheClearReadback {
            selectedClears += scope to keys.toList()
            return CacheClearReadback(scope, checkedTargets = 1, remainingTargets = if (fail) 1 else 0)
        }

        override fun clearAllImages(scope: ServerCacheScope): CacheClearReadback {
            allClears += scope
            return CacheClearReadback(scope, checkedTargets = 1, remainingTargets = if (fail) 1 else 0)
        }
    }

    private class FakeScopedImageLoaderClearer(
        private val invalidations: ScopedImageLoaderInvalidations,
    ) : ScopedImageLoaderClearer {
        val loaderClears = mutableListOf<ServerCacheScope>()

        override fun clearImageLoaderState(scope: ServerCacheScope) {
            loaderClears += scope
            invalidations.invalidate(scope)
        }
    }
}
