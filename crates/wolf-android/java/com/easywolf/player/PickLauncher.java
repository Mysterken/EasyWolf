// crates/wolf-android/java/com/easywolf/player/PickLauncher.java
package com.easywolf.player;

/**
 * Starts the file picker on the UI thread. A class of its own, not an anonymous {@link Runnable}:
 * the SDK's d8 crashes on inner classes compiled by a recent JDK.
 */
class PickLauncher implements Runnable {
    private final EasyWolfActivity activity;
    private final boolean folder;

    PickLauncher(EasyWolfActivity activity, boolean folder) {
        this.activity = activity;
        this.folder = folder;
    }

    @Override
    public void run() {
        activity.launchPicker(folder);
    }
}
