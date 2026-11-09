package com.easywolf.player;

/**
 * Opens the system's share sheet on the UI thread. A class of its own, not an anonymous
 * {@link Runnable}: the SDK's d8 crashes on inner classes compiled by a recent JDK.
 */
class ShareLauncher implements Runnable {
    private final EasyWolfActivity activity;
    private final String subject;
    private final String text;

    ShareLauncher(EasyWolfActivity activity, String subject, String text) {
        this.activity = activity;
        this.subject = subject;
        this.text = text;
    }

    @Override
    public void run() {
        activity.launchShare(subject, text);
    }
}
