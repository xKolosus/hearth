package dev.hearth.phone;

/** The functions of {@code src/java.rs}: what looks at the PCs while the app is off the screen. */
final class Watch {
    static {
        System.loadLibrary("hearth_phone");
    }

    private Watch() {}

    /** Looks at every PC kept in this folder. */
    static native void begin(String filesDir);

    /** The app came to the screen, where the person sees it all, or left it. */
    static native void look(boolean onScreen);

    /** A network came. */
    static native void retry();

    /** Waits for the next event: a kind and its fields, a line each. Null once {@link #end} was called. */
    static native String next();

    static native void end();
}
