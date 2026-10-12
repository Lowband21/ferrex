package com.ferrex.android.core.image

/** Composition selects a display occurrence; late callbacks and disposal cannot select one. */
internal class MediaArtRequestFence {
    private var identity: List<Any?>? = null
    private var token: Any? = null

    fun begin(identity: List<Any?>, token: Any): Boolean {
        if (current(identity, token)) return false
        this.identity = identity
        this.token = token
        return true
    }

    fun current(identity: List<Any?>, token: Any): Boolean = this.identity == identity && this.token === token

    fun end(token: Any): Boolean {
        if (this.token !== token) return false
        identity = null
        this.token = null
        return true
    }
}
