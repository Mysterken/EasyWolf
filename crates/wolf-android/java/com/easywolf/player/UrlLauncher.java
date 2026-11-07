// crates/wolf-android/java/com/easywolf/player/UrlLauncher.java
package com.easywolf.player;

/**
 * Opens a link in the system's browser on the UI thread. A class of its own, not an anonymous
 * {@link Runnable}: the SDK's d8 crashes on inner classes compiled by a recent JDK.
 */
class UrlLauncher implements Runnable {
    private final EasyWolfActivity activity;
    private final String url;

    UrlLauncher(EasyWolfActivity activity, String url) {
        this.activity = activity;
        this.url = url;
    }

    @Override
    public void run() {
        activity.launchUrl(url);
    }
}
