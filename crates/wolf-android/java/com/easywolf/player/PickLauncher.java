// crates/wolf-android/java/com/easywolf/player/PickLauncher.java
package com.easywolf.player;

/**
 * Starts the file picker, or the save-to dialog, on the UI thread. A class of its own, not an anonymous {@link Runnable}:
 * the SDK's d8 crashes on inner classes compiled by a recent JDK.
 */
class PickLauncher implements Runnable {
    private final EasyWolfActivity activity;
    private final int request;
    /** The suggested file name of a create-document request, else null. */
    private final String name;

    PickLauncher(EasyWolfActivity activity, int request) {
        this(activity, request, null);
    }

    PickLauncher(EasyWolfActivity activity, int request, String name) {
        this.activity = activity;
        this.request = request;
        this.name = name;
    }

    @Override
    public void run() {
        activity.launchPicker(request, name);
    }
}
