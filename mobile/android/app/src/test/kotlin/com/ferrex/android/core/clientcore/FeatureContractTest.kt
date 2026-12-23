package com.ferrex.android.core.clientcore

import com.ferrex.connectivity.AccountClientHandle
import com.ferrex.connectivity.CatalogOptions
import com.ferrex.connectivity.CatalogRequestHandle
import com.ferrex.connectivity.CatalogValue
import com.ferrex.connectivity.Outputs
import com.ferrex.connectivity.Presentation
import com.ferrex.connectivity.CatalogIndexHandle
import com.ferrex.connectivity.CatalogIndexQuery
import com.ferrex.connectivity.CatalogIndexRequest
import com.ferrex.connectivity.CatalogIndexScope
import com.ferrex.connectivity.CatalogMediaKind
import com.ferrex.connectivity.CatalogSort
import com.ferrex.connectivity.CatalogSortOrder
import com.ferrex.connectivity.ChannelBase
import com.ferrex.connectivity.ChannelClientHandle
import com.ferrex.connectivity.ChannelKind
import com.ferrex.connectivity.CollectionAuthoringHandle
import com.ferrex.connectivity.CollectionChanges
import com.ferrex.connectivity.CollectionDirectoryHandle
import com.ferrex.connectivity.CollectionItemsHandle
import com.ferrex.connectivity.ContentId
import com.ferrex.connectivity.ContentKind
import com.ferrex.connectivity.ContentRoute
import com.ferrex.connectivity.DiscoverPoll
import com.ferrex.connectivity.DiscoverRequestHandle
import com.ferrex.connectivity.FeatureGrant
import com.ferrex.connectivity.FeatureMethod
import com.ferrex.connectivity.FeatureRequestException
import com.ferrex.connectivity.ReferenceRequestHandle
import com.ferrex.connectivity.ResponseException
import com.ferrex.connectivity.SearchQuery
import com.ferrex.connectivity.SearchRequestHandle
import com.ferrex.connectivity.SearchSection
import com.ferrex.connectivity.SubtitlePreference
import com.ferrex.connectivity.collectionCapture
import com.ferrex.connectivity.collectionWritePlan
import com.ferrex.connectivity.decodeCatalogIndexCapabilities
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test

/** Server-rendered answers through the same generated bindings the mobile clients link. */
class FeatureContractTest {
    @Test fun catalogScopesTheContinuationAudioClockAndResource() {
        val directory = CatalogRequestHandle.directory(grant).use { call ->
            val dispatch = call.request(grant)
            assertEquals("x-ferrex-catalog-version", dispatch.versionHeader)
            assertEquals("1", dispatch.version)
            val bytes = ClientCoreCorpus.fixture("catalog_directory", "permitted").bytes
            (call.decode(grant, 0L, 200u, null, bytes).value as CatalogValue.Directory).session
        }
        directory.use {
            val entries = it.libraries(grant)
            assertEquals(listOf("music", "personal_videos"), entries.map { entry -> entry.family })
            assertEquals(true, entries[1].isPrivate)
            val page = it.page(entries[0].id, 1u).use { call ->
                call.decode(grant, 0L, 200u, null, ClientCoreCorpus.fixture("catalog_page", "music").bytes)
            }
            val item = (page.value as CatalogValue.Page).page.titles.single()
            val options = CatalogOptions(Outputs(true, false, false, false, false, false), Presentation.AUDIO, null, null)
            val plan = it.open(item, options).use { call ->
                assertEquals(false, call.request(grant).request.readOnly)
                val bytes = ClientCoreCorpus.fixture("catalog_open", "audio").bytes
                (call.decode(grant, 0L, 200u, null, bytes).value as CatalogValue.Opened).plan
            }
            val stale = grant.copy(policyRevision = 8, permittedLibraries = listOf(id(0xa1)))
            requireNotNull(page.next).use { next ->
                assertThrows(FeatureRequestException.Stale::class.java) { next.request(stale) }
            }
            plan.use { opened ->
                val part = opened.parts(grant, 0u, 1u).single()
                val clock = opened.timeline(grant, part.id)
                assertEquals(true, clock.audio)
                assertEquals(false, clock.videoSurface)
                assertEquals(1234uL, clock.resumeSourceMs)
                assertThrows(FeatureRequestException.Stale::class.java) { opened.resource(stale, part.id, 0L) }
            }
        }
    }

    private fun id(n: Int) = "00000000-0000-4000-8000-" + n.toString(16).padStart(12, '0')
    private val grant = FeatureGrant(id(0xacc), id(0x5e), 7, 11, listOf(id(0xa1), id(0xa2)))

    @Test fun referencesAreBoundToTheExactBatchAndGrant() {
        val bytes = ClientCoreCorpus.fixture("media_references", "visible_and_missing").bytes
        val items = listOf(
            ContentId(ContentKind.MOVIE, id(0x101)), ContentId(ContentKind.SERIES, id(0x202)),
            ContentId(ContentKind.SEASON, id(0x301)), ContentId(ContentKind.EPISODE, id(0x401)),
        )
        ReferenceRequestHandle(grant, id(0xbeef), items).use { batch ->
            assertEquals(FeatureMethod.POST, batch.request().method)
            assertEquals(true, batch.request().readOnly)
            val resolved = batch.decode(200u, null, bytes)
            assertEquals(items, resolved.map { it.item })
            assertNull(resolved.first().route)
            assertEquals(id(0x201), resolved[2].route?.seriesId)
            assertEquals(id(0x301), resolved[3].route?.seasonId)
        }
        assertThrows(FeatureRequestException.Invalid::class.java) {
            ReferenceRequestHandle(grant.copy(policyRevision = 0), id(0xbeef), items).close()
        }
        ReferenceRequestHandle(grant.copy(permittedLibraries = listOf(id(0xa1))), id(0xbeef), items).use { batch ->
            assertThrows(ResponseException.Forbidden::class.java) { batch.decode(200u, null, bytes) }
        }
        ReferenceRequestHandle(grant, id(0xbeef), items.reversed()).use { batch ->
            assertThrows(ResponseException.Malformed::class.java) { batch.decode(200u, null, bytes) }
        }
    }

    @Test fun groupedSearchKeepsEpisodeEvidenceAndTextOffsets() {
        val bytes = ClientCoreCorpus.fixture("search", "series_matches").bytes
        val query = SearchQuery("the cafe no", CatalogMediaKind.SERIES, listOf(id(0xa2)), 1u, null)
        SearchRequestHandle(grant, query).use { search ->
            assertEquals("/api/v1/search", search.request().path)
            val page = search.decode(200u, null, bytes)
            assertEquals(2u, page.totalGroups)
            assertEquals("7b7d", page.nextCursor)
            val group = page.groups.single()
            assertEquals(SearchSection.TITLES, group.section)
            val child = group.episodes.single()
            assertEquals(group.parent.route.item.mediaId, child.route.seriesId)
            assertEquals(com.ferrex.android.core.search.titleHighlightRanges(child.title, query.text),
                child.highlights.map { it.start.toInt() until it.end.toInt() })
        }
        SearchRequestHandle(grant, query.copy(tab = CatalogMediaKind.MOVIE)).use { other ->
            assertThrows(ResponseException.Malformed::class.java) { other.decode(200u, null, bytes) }
        }
    }

    @Test fun discoveryAnswersRequireTheOriginalRunAndRequest() {
        val bytes = ClientCoreCorpus.fixture("discover", "suggestions").bytes
        val start = """{"status":"success","data":{"proposal_id":"${id(0x901)}","run_id":"${id(0x902)}"}}""".encodeToByteArray()
        DiscoverRequestHandle(grant, id(0xabc), "Winter series").use { request ->
            assertEquals(false, request.start().readOnly)
            request.started(200u, null, start).use { run ->
                val result = run.decode(200u, null, bytes) as DiscoverPoll.Ready
                assertEquals(listOf("Series from 2021"), result.page.choices.single().facts)
                assertEquals("A wintry setting.", result.page.choices.single().interpretation)
                assertEquals("/api/v1/discovery/proposals/${id(0x901)}/cancel", run.cancel().path)
                assertEquals(false, run.cancel().readOnly)
            }
        }
        DiscoverRequestHandle(grant, id(0xdef), "Winter series").use { stale ->
            stale.started(200u, null, start).use { other ->
                assertThrows(ResponseException.Malformed::class.java) { other.decode(200u, null, bytes) }
            }
        }
    }

    @Test fun aFilteredCollectionDirectoryCanEndOnALaterPage() {
        val first = """{"status":"success","data":{"collections":[],"page":{"limit":250,"next_cursor":"250","total":2}}}"""
        val root = Json.parseToJsonElement(ClientCoreCorpus.fixture("collections", "personal").bytes.decodeToString()).jsonObject
        val data = root.getValue("data").jsonObject
        val page = data.getValue("page").jsonObject
        val last = JsonObject(data + ("page" to JsonObject(page + ("total" to JsonPrimitive(252)))))
        val body = JsonObject(root + ("data" to last)).toString().encodeToByteArray()
        CollectionDirectoryHandle(grant).use { read ->
            assertEquals(true, read.decode(200u, null, first.encodeToByteArray()).more)
            assertEquals("250", read.request().query.single { it.name == "cursor" }.value)
            val visible = read.decode(200u, null, body)
            assertEquals(false, visible.more)
            assertEquals(listOf("Weekend"), visible.collections.map { it.title })
        }
    }

    @Test fun onlyVisibleCollectionsAndConsistentPagesCanBeDisplayed() {
        val header = CollectionDirectoryHandle(grant).use { directory ->
            val result = directory.decode(200u, null, ClientCoreCorpus.fixture("collections", "personal").bytes)
            assertEquals(false, result.more)
            result.collections.single()
        }
        assertEquals("Weekend", header.title)
        val bytes = ClientCoreCorpus.fixture("collection_items", "normal").bytes
        CollectionItemsHandle(header.id, header.revision).use { read ->
            assertEquals("normal", read.request().query.first().value)
            val items = read.decode(200u, null, bytes).items
            assertEquals(listOf(ContentKind.MOVIE, ContentKind.SERIES, ContentKind.SEASON, ContentKind.EPISODE),
                items.map { it.item.kind })
            assertNull(items.last().title)
        }
        CollectionItemsHandle(header.id, 18uL).use { stale ->
            assertThrows(ResponseException.Conflict::class.java) { stale.decode(200u, null, bytes) }
        }
    }

    @Test fun canonicalCollectionEditHashAgreesWithTheAndroidJournal() {
        val caps = ClientCoreCorpus.fixture("collection_authoring", "v1").bytes
        val snapshot = ClientCoreCorpus.fixture("collection_edits", "restricted").bytes
        val header = CollectionDirectoryHandle(grant).use {
            it.decode(200u, null, ClientCoreCorpus.fixture("collections", "personal").bytes).collections.single()
        }
        CollectionAuthoringHandle.decode(grant, 200u, null, caps).use { authoring ->
            authoring.snapshot(header, 200u, null, snapshot).use { base ->
                val hidden = base.window(1u, 256u).single()
                assertEquals(true, hidden.restricted)
                assertNull(hidden.item)
                val changes = CollectionChanges("Updated", listOf("key-1"), emptyList(), emptyList())
                val cmd = base.prepare(grant, id(0x777), changes)
                val android = com.ferrex.android.core.collections.CollectionAuthoringCommand(
                    cmd.kind, cmd.operation, cmd.collection, cmd.body.decodeToString())
                android.validate()
                assertEquals(android.payloadHash, collectionWritePlan(cmd, grant.serverId).payloadHash)
            }
        }
    }

    @Test fun savingACatalogQueryMatchesTheAndroidJournal() {
        fun fixture(family: String, name: String) = ClientCoreCorpus.fixture(family, name).bytes
        val caps = decodeCatalogIndexCapabilities(200u, null, fixture("catalog_index_capabilities", "current"))
        val query = CatalogIndexQuery(CatalogSort.TITLE, CatalogSortOrder.ASCENDING, emptyList(), emptyList(), null, null, null, null, null)
        val library = CatalogIndexScope.Library(id(0xa1), CatalogMediaKind.MOVIE)
        val capture = CatalogIndexRequest(id(0xbef1), library, query, caps, null).use { request ->
            CatalogIndexHandle.decodeAnswer(request, 200u, null, fixture("catalog_index_library", "movies")).use {
                requireNotNull(collectionCapture(it))
            }
        }
        val capsBytes = fixture("collection_authoring", "v1")
        capture.use {
            CollectionAuthoringHandle.decode(grant, 200u, null, capsBytes).use { authoring ->
                capture.confirmed(authoring, 200u, null, fixture("collection_preview", "movies")).use { base ->
                    assertEquals(2u, base.count())
                    val cmd = base.prepare(grant, id(0x777), "Weekend", null)
                    val android = com.ferrex.android.core.collections.CollectionAuthoringCommand(
                        cmd.kind, cmd.operation, cmd.collection, cmd.body.decodeToString())
                    android.validate()
                    assertEquals(android.payloadHash, collectionWritePlan(cmd, grant.serverId).payloadHash)
                }
            }
        }
    }

    @Test fun aColdMovieIsBoundToItsFileAndLibrary() {
        val bytes = ClientCoreCorpus.fixture("movie_reference", "detail").bytes
        ReferenceRequestHandle(grant, id(0xbeef), listOf(ContentId(ContentKind.MOVIE, id(0x110)))).use { request ->
            val movie = requireNotNull(request.decodeMovie(200u, null, bytes))
            assertEquals(listOf(movie), request.decodeMovies(200u, null, bytes))
            assertEquals(id(0xa1), movie.route.libraryId)
            assertEquals(id(0xf2), movie.fileId)
            assertEquals("A summer on the coast.", movie.overview)
            assertEquals(101u, movie.runtimeMinutes)
        }
    }

    @Test fun bothClientsAgreeOnNegotiationPrivateCardsAndDeviceOwnership() {
        val capabilities = ClientCoreCorpus.fixture("channel_capabilities", "negotiated")
        val directory = ClientCoreCorpus.fixture("channel_directory", "both")
        val mode = ClientCoreCorpus.fixture("channel_mode", "active")
        val forecast = ClientCoreCorpus.fixture("channel_forecast", "personal")
        val json = com.ferrex.android.core.channels.channelJson
        val android = json.decodeFromString<com.ferrex.android.core.channels.ChannelCapabilities>(capabilities.data.toString())
        val documents = json.decodeFromString<List<com.ferrex.android.core.channels.ChannelDocument>>(
            (directory.json as kotlinx.serialization.json.JsonObject).getValue("data").toString(),
        )
        ChannelClientHandle(grant, 200u, null, capabilities.bytes).use { client ->
            assertEquals(android.personalSupported, client.support().personal)
            assertEquals(android.collectionSupported, client.support().collections)
            assertEquals(documents.map { it.title }, client.cards(200u, null, directory.bytes).map { it.title })
            val current = client.decodeMode(id(0xd1), 200u, null, mode.bytes)
            assertEquals(true, current.onThisDevice)
            assertEquals(false, client.decodeMode(id(0xd2), 200u, null, mode.bytes).onThisDevice)
            val result = client.decodeForecast(documents.last().revision.toULong(), 50u, 200u, null, forecast.bytes)
            assertEquals(id(0x401), result.programme.single().item.mediaId)
            assertThrows(ResponseException.Malformed::class.java) { client.decodeForecast(5uL, 50u, 200u, null, forecast.bytes) }
        }
    }

    @Test fun channelUpdatesUseThePreviewAndTheObservedRevision() {
        val capabilities = ClientCoreCorpus.fixture("channel_capabilities", "negotiated")
        val preview = ClientCoreCorpus.fixture("channel_preview", "manual")
        val route = ContentRoute(ContentId(ContentKind.MOVIE, id(0x110)), id(0xa1), null, null)
        val series = ClientCoreCorpus.fixture("series_reference", "follow")
        ReferenceRequestHandle(grant, id(0xbeef), listOf(ContentId(ContentKind.SERIES, id(0x201)))).use { ref ->
            assertEquals(id(0xa2), ref.decodeSeries(400uL, 200u, null, series.bytes)?.libraryId)
            assertEquals(true, runCatching { ref.decodeSeries(401uL, 200u, null, series.bytes) }.isFailure)
        }
        val base = ChannelBase(id(0xca1), 3uL, ChannelKind.FINITE)
        ChannelClientHandle(grant, 200u, null, capabilities.bytes).use { client ->
            client.manual("Coast", listOf(route), 50u, base).use { draft ->
                draft.confirm(200u, null, preview.bytes).use { confirmed ->
                    assertEquals(1_700_000_000_000L, confirmed.view().expiresMs)
                    confirmed.save(grant, id(8), 1_699_999_999_000L).use { edit ->
                        val request = edit.request(grant)
                        assertEquals(FeatureMethod.PUT, request.method)
                        val json = com.ferrex.android.core.channels.channelRequestJson
                        val value = json.decodeFromString<com.ferrex.android.core.channels.ChannelUpdateRequest>(
                            checkNotNull(request.body).decodeToString(),
                        )
                        assertEquals(id(0xca0), value.preview_id)
                        assertEquals(id(8), value.command_id)
                        assertEquals(3L, value.expected_revision)
                    }
                }
            }
            client.archive(base, true).use { assertNull(it.operation()) }
        }
    }

    @Test fun renameReceiptReturnsTheAssignedNameOnlyForTheMatchingDevice() {
        val action = com.ferrex.connectivity.DeviceAction.RENAME
        val body = """{"status":"success","data":{"device_id":"${id(0xd3)}","device_name":"Living room (2)"}}""".encodeToByteArray()
        AccountClientHandle(grant, id(0xd2), true).use { client ->
            assertEquals("Living room (2)", client.changedDevice(action, id(0xd3), "Living room", 200u, null, body))
            assertThrows(ResponseException.Malformed::class.java) {
                client.changedDevice(action, id(0xd2), "Living room", 200u, null, body)
            }
        }
    }

    @Test fun accountPermissionsAndDuplicateDeviceNamesMatchAndroid() {
        val devices = ClientCoreCorpus.fixture("account_devices", "same_label")
        val permissions = ClientCoreCorpus.fixture("account_permissions", "operator")
        val json = kotlinx.serialization.json.Json { ignoreUnknownKeys = true }
        val roles = json.decodeFromString<com.ferrex.android.core.admin.AdminPermissions>(permissions.data.toString())
        val android = json.decodeFromString<List<com.ferrex.android.core.admin.AdminDevice>>(
            (devices.json as kotlinx.serialization.json.JsonObject).getValue("data").toString(),
        )
        AccountClientHandle(grant, id(0xd2), true).use { client ->
            val result = client.decodeDevices(listOf(id(0xd2)), 200u, null, devices.bytes)
            assertEquals(android.map { it.name }, result.map { it.name })
            assertEquals(id(0xd2), result.single { it.current }.id)
            assertEquals(id(0xd2), result.single { it.remembered }.id)
            val rights = client.decodePermissions(200u, null, permissions.bytes)
            assertEquals(roles.admin, rights.administrator)
            assertEquals(roles.permissions.filterValues { it }.keys, rights.granted.toSet())
        }
        AccountClientHandle(grant, id(0xd2), false).use { client ->
            val prefs = ClientCoreCorpus.fixture("account_preferences", "on")
            assertEquals(SubtitlePreference.ON, client.decodeSubtitles(null, 200u, null, prefs.bytes))
            assertEquals(emptyList<String>(), client.decodePermissions(200u, null, permissions.bytes).granted)
        }
    }

    @Test fun userDirectoryAndRolesMatchTheAndroidAdministrationPages() {
        val users = ClientCoreCorpus.fixture("admin_users", "directory")
        val roles = ClientCoreCorpus.fixture("admin_roles", "default")
        val permissions = ClientCoreCorpus.fixture("account_permissions", "operator")
        val json = kotlinx.serialization.json.Json { ignoreUnknownKeys = true }
        val page = json.decodeFromString<com.ferrex.android.core.admin.AdminUserPage>(users.data.toString())
        val expected = json.decodeFromString<com.ferrex.android.core.admin.AdminRoles>(roles.data.toString())
        AccountClientHandle(grant, id(0xd2), true).use { client ->
            client.administration(200u, null, permissions.bytes).use { admin ->
                admin.users().use { directory ->
                    val result = directory.accept(200u, null, users.bytes)
                    assertEquals(page.total, result.users.size)
                    assertEquals(page.users.map { it.is_active }, result.users.map { it.active })
                    assertEquals(true, result.complete)
                }
                val actual = admin.decodeRoles(200u, null, roles.bytes)
                assertEquals(expected.roles.map { it.permissions }, actual.map { it.permissions })
                assertEquals(false, admin.rights().administrator)
            }
        }
    }

    @Test fun managementAssignmentsRespectTheEffectiveOverride() {
        AccountClientHandle(grant, id(0xd2), true).use { client ->
            val permissions = ClientCoreCorpus.fixture("account_permissions", "operator")
            client.administration(200u, null, permissions.bytes).use { admin ->
                val target = id(1)
                admin.assign(target, listOf(id(0xe2))).use { action ->
                    assertEquals("/api/v1/users/$target/roles", action.request().path)
                    assertEquals(target, action.acknowledge(200u, null, """{"status":"success","data":null}""".encodeToByteArray()))
                }
                assertEquals(true, runCatching { admin.deleteUser(target) }.isFailure)
            }
        }
    }

    @Test fun androidAndSharedAdministratorLibraryConfigurationAgree() {
        val libraries = ClientCoreCorpus.fixture("admin_libraries", "movies")
        val permissions = ClientCoreCorpus.fixture("account_permissions", "operator")
        val json = kotlinx.serialization.json.Json { ignoreUnknownKeys = true }
        val actual = json.decodeFromString<List<com.ferrex.android.core.admin.AdminLibrary>>(
            (libraries.json as kotlinx.serialization.json.JsonObject).getValue("data").toString(),
        ).single()
        AccountClientHandle(grant, id(0xd2), true).use { client ->
            client.administration(200u, null, permissions.bytes).use { limited ->
                val shared = limited.decodeLibraries(200u, null, libraries.bytes).single()
                assertEquals(actual.id, shared.id)
                assertEquals(actual.paths, shared.settings.paths)
                assertEquals(actual.movie_ref_batch_size, shared.settings.movieRefBatchSize.toInt())
                assertEquals(true, runCatching { limited.security() }.isFailure)
            }
            val admin = permissions.bytes.decodeToString().replace("operator", "admin").encodeToByteArray()
            client.administration(200u, null, admin).use { access ->
                val body = ClientCoreCorpus.fixture("admin_security", "complete")
                val rules = access.decodeSecurity(null, 200u, null, body.bytes)
                assertEquals(false, rules.deviceTrustPolicy.adminPinUnlockEnabled)
            }
        }
    }

    @Test fun scanRunMatchesAndroidDurableState() {
        val caps = """{"status":"success","data":{"version":1,"durable_run_status":true,"durable_start_commands":true,"start_command_replay":false,"library_active_runs":true}}"""
        val rights = ClientCoreCorpus.fixture("account_permissions", "operator").bytes.decodeToString()
            .replace("libraries:read", "libraries:scan").encodeToByteArray()
        val scans = ClientCoreCorpus.fixture("admin_scans", "manual")
        val json = kotlinx.serialization.json.Json { ignoreUnknownKeys = true }
        val expected = json.decodeFromString<com.ferrex.android.core.admin.AdminActiveRuns>(scans.data.toString()).runs.single()
        expected.validate(id(0xa1))
        AccountClientHandle(grant, id(0xd2), true).use { client ->
            client.administration(200u, null, rights).use { admin ->
                admin.scans(id(0xa1), 200u, null, caps.encodeToByteArray()).use { scan ->
                    val run = scan.decodeActive(200u, null, scans.bytes).single()
                    assertEquals(expected.scan_id, run.id)
                    assertEquals(expected.correlation_id, run.correlation)
                    assertEquals(expected.completed_items, run.completed.toLong())
                    assertEquals(false, scan.supportsReplay())
                }
            }
        }
    }
}
