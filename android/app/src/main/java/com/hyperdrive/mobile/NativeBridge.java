package com.hyperdrive.mobile;

public final class NativeBridge {
    static {
        System.loadLibrary("hyperdrive_android");
    }

    private NativeBridge() {}

    public static native long nativeOpenServer(
            String path,
            boolean create,
            long capacityBlocks,
            long journalBytes,
            long checkpointBytes,
            byte[] diskUuid,
            byte[] serverNonce,
            long sessionId,
            String deviceName,
            int maxRequestBlocks,
            boolean readOnly,
            boolean allowTrim);

    public static native long nativeOpenServerEncrypted(
            String path,
            boolean create,
            long capacityBlocks,
            long journalBytes,
            long checkpointBytes,
            byte[] diskUuid,
            byte[] serverNonce,
            long sessionId,
            String deviceName,
            int maxRequestBlocks,
            boolean readOnly,
            boolean allowTrim,
            byte[] volumeKey);

    public static native boolean nativeCloseServer(long handle);

    public static native byte[] nativeFeed(long handle, byte[] chunk, long nowMs);

    public static native byte[] nativePoll(long handle, long nowMs);

    public static native byte[] nativeTransportLost(long handle, long nowMs);

    public static native byte[] nativeDisconnect(long handle, int reason, long nowMs);

    public static native String nativeState(long handle);

    public static native long nativeCommittedSequence(long handle);

    public static native long nativePendingRequests(long handle);

    public static native long nativeCapacityBlocks(long handle);

    public static native long nativeAllocatedBlocks(long handle);

    public static native long nativeRecoveryTransactions(long handle);

    public static native boolean nativeRecoveryTailDiscarded(long handle);

    public static native long nativeStoreGeneration(long handle);

    public static native long nativeJournalBytesUsed(long handle);

    public static native boolean nativeReadOnly(long handle);

    public static native boolean nativeAllowTrim(long handle);

    public static native boolean nativeEncrypted(long handle);

    public static native long nativeKeyEpoch(long handle);

    public static native long nativeStoreFormatVersion(long handle);

    public static native byte[] nativeGenerateIdentity();

    public static native long nativeStartTransport(
            long hostHandle,
            byte[] identityBundle,
            int bindPort,
            boolean requireAuth,
            byte[] pairedFingerprints);

    public static native boolean nativeStopTransport(long transportHandle);

    public static native int nativeTransportPort(long transportHandle);

    public static native String nativeCreatePairingOffer(
            long transportHandle,
            String advertisedHost,
            long nowMs);

    public static native void nativeCancelPairingOffer(long transportHandle);

    public static native byte[] nativePairedFingerprints(long transportHandle);

    public static native boolean nativeTransportRunning(long transportHandle);

    public static native boolean nativeTransportAuthRequired(long transportHandle);

    public static native boolean nativeTransportPairingActive(long transportHandle);

    public static native int nativeTransportPairedCount(long transportHandle);

    public static native int nativeTransportActiveSessions(long transportHandle);

    public static native long nativeTransportTotalConnections(long transportHandle);

    public static native long nativeTransportTotalSessions(long transportHandle);

    public static native long nativeTransportTotalPairings(long transportHandle);

    public static native long nativeTransportFailedConnections(long transportHandle);

    public static native String nativeTransportLastError(long transportHandle);
}
