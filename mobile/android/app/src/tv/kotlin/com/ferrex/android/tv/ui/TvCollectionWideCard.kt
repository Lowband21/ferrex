package com.ferrex.android.tv.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.Surface
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.browse.BrowseMediaPresentation
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.tv.ui.foundation.TvActionRole

/** Approved 044 Wide card; immutable server/cache content and explicit existing actions only. */
@Composable
internal fun TvCollectionWideCard(
    card: TvPosterEntry,
    presentation: BrowseMediaPresentation?,
    images: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    detailsRequester: FocusRequester?,
    playRequester: FocusRequester?,
    onDetailsFocused: () -> Unit,
    onPlayFocused: () -> Unit,
    onDetails: () -> Unit,
    onPlay: (() -> Unit)?,
    detailsTag: String,
    playTag: String,
    modifier: Modifier = Modifier,
    playLabel: String = "Play",
    detailsEnabled: Boolean = true,
    semanticTitle: String = card.title,
) {
    var hasFocus by remember { mutableStateOf(false) }
    Surface(
        modifier = modifier.onFocusChanged { hasFocus = it.hasFocus },
        color = Color(0xFF111B23),
        shape = RoundedCornerShape(4.dp),
        border = BorderStroke(1.dp, if (hasFocus) Color(0xFF85C6C8) else Color(0xFF293C44)),
    ) {
        Column {
            TvBackdrop(card.backdropKey, card.title, card.backdropFallbackPath, images, imageLoader, scope,
                Modifier.fillMaxWidth().height(TvCompactGeometry.wideBackdropHeight),
                placeholderLabel = if(card.artworkNotLoaded) "Artwork not loaded" else "No backdrop", shape = RectangleShape)
            Box {
                TvBackdrop(card.backdropKey, card.title, card.backdropFallbackPath, images, imageLoader, scope,
                    Modifier.matchParentSize(), reflection = true, shape = RectangleShape)
                Box(Modifier.matchParentSize().background(Color(0xFF0A1117).copy(alpha = 0.72f)))
                Column(Modifier.padding(horizontal = 10.dp).padding(bottom = 6.dp)) {
                    Row(Modifier.heightIn(min = 64.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Box(Modifier.width(44.dp).offset(y = (-16).dp)) {
                            if (card.artworkNotLoaded) PosterPlaceholder("Artwork not loaded", RoundedCornerShape(2.dp))
                            else Poster(card.imageKey, card.title, card.publicFallbackPath, images, imageLoader, scope,
                                shape = RoundedCornerShape(2.dp), compactMissingPoster = detailsEnabled)
                        }
                        Column(Modifier.weight(1f).padding(top = 9.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                            TvCompactText(card.title, TvCompactTextRole.WideTitle, maxLines = 2)
                            TvCompactText(card.subtitle, TvCompactTextRole.Metadata, maxLines = 2)
                            if (!presentation?.genres.isNullOrEmpty()) TvCompactText(presentation!!.genres.joinToString(" · "), TvCompactTextRole.Metadata, maxLines = 2)
                        }
                    }
                    TvCompactText(presentation?.synopsis?.takeIf { it.isNotBlank() } ?: if(presentation==null) "Synopsis not loaded" else "Synopsis unavailable",
                        modifier = Modifier.padding(top = 8.dp, bottom = 4.dp).heightIn(min = 32.dp), maxLines = 3)
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        TvCompactButton(playLabel, onClick = { onPlay?.invoke() }, enabled = onPlay != null,
                            role = TvActionRole.Primary, focusRequester = playRequester,
                            contentDescription = "$playLabel $semanticTitle", testTag = playTag, onFocused = onPlayFocused,
                            containerColor = Color(0xFFB77A53).copy(alpha=if(onPlay==null) 0.3f else 1f),
                            containerShape = RoundedCornerShape(2.dp),
                            contentColor = Color(0xFFF2F2EB).copy(alpha=if(onPlay==null) 0.38f else 1f)) {
                            Row(horizontalArrangement = Arrangement.spacedBy(7.dp), verticalAlignment=androidx.compose.ui.Alignment.CenterVertically) {
                                TvCollectionActionIcon(play=true)
                                TvCompactText(playLabel, TvCompactTextRole.Body, color=LocalContentColor.current)
                            }
                        }
                        TvCompactButton("Details", onDetails, focusRequester = detailsRequester, enabled = detailsEnabled,
                            contentDescription = "Details for $semanticTitle", testTag = detailsTag, onFocused = onDetailsFocused,
                            containerColor = Color(0xFF1B343C).copy(alpha=if(detailsEnabled) 1f else 0.3f),
                            containerShape = RoundedCornerShape(2.dp),
                            contentColor = Color(0xFFF2F2EB).copy(alpha=if(detailsEnabled) 1f else 0.38f)) {
                            Row(horizontalArrangement = Arrangement.spacedBy(7.dp), verticalAlignment=androidx.compose.ui.Alignment.CenterVertically) {
                                TvCollectionActionIcon(play=false)
                                TvCompactText("Details", TvCompactTextRole.Body, color=LocalContentColor.current)
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun TvCollectionActionIcon(play: Boolean) {
    val color=LocalContentColor.current
    Canvas(Modifier.size(12.dp)) {
        if(play) drawPath(Path().apply { moveTo(size.width*.25f,size.height*.1f);lineTo(size.width*.9f,size.height*.5f);lineTo(size.width*.25f,size.height*.9f);close() },color)
        else {
            drawCircle(color,radius=size.width*.43f,style=androidx.compose.ui.graphics.drawscope.Stroke(1.dp.toPx()))
            drawCircle(color,radius=.7.dp.toPx(),center=Offset(size.width*.5f,size.height*.3f))
            drawLine(color,Offset(size.width*.5f,size.height*.45f),Offset(size.width*.5f,size.height*.75f),1.dp.toPx())
        }
    }
}
