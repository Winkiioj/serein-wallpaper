// Part of the GPL-2.0 DepotDownloader helper shipped with Serein.
// No plaintext account files. The protected blob belongs to this Windows user.
using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text.Json;

namespace DepotDownloader;

sealed class AccountSettingsStore
{
    internal static readonly AccountSettingsStore Instance = new();
    public ConcurrentDictionary<string, int> ContentServerPenalty { get; } = new();
    public Dictionary<string, string> LoginTokens { get; } = new(StringComparer.OrdinalIgnoreCase);
    public Dictionary<string, string> GuardData { get; } = new(StringComparer.OrdinalIgnoreCase);
    const string Session = "session.dpapi";
    internal static bool Invalidated;
    // SteamKit invokes this on receipt of QR credentials and on token rejection.
    // Commit a new token only after the Steam network confirms login.
    public static void Save()
    {
        if (Instance.LoginTokens.Count == 0) {
            Invalidated = true;
            File.Delete(Session);
        }
    }
    internal static string Restore()
    {
        if (!File.Exists(Session)) return null;
        try {
            var secret = ProtectedData.Unprotect(File.ReadAllBytes(Session), null, DataProtectionScope.CurrentUser);
            try {
                var pair = JsonSerializer.Deserialize<string[]>(secret);
                if (pair is not {Length: 2} || pair.Any(string.IsNullOrWhiteSpace)) return null;
                Instance.LoginTokens[pair[0]] = pair[1];
                return pair[0];
            } finally { CryptographicOperations.ZeroMemory(secret); }
        } catch (CryptographicException) { return null; }
          catch (JsonException) { return null; }
    }
    internal static void Commit()
    {
        var account = Instance.LoginTokens.Single();
        var bytes = JsonSerializer.SerializeToUtf8Bytes(new[]{account.Key,account.Value});
        try {
            var encrypted = ProtectedData.Protect(bytes,null,DataProtectionScope.CurrentUser);
            File.WriteAllBytes(Session + ".new", encrypted);
            File.Move(Session + ".new", Session, true);
        } finally { CryptographicOperations.ZeroMemory(bytes); }
    }
}
static class PlatformUtilities
{
    public static void SetExecutable(string path, bool value) { } // Windows only.
}
static class Ansi
{
    public enum ProgressState { Hidden, Indeterminate }
    public static void Progress(ProgressState state) { }
    static int last = -1;
    public static void Progress(ulong downloaded, ulong total)
    {
        if (total == 0) return;
        var percent = (int)Math.Min(99, 100d * downloaded / total);
        if (percent > last) {
            last = percent;
            Workshop.Send(new {kind="progress",percent});
        }
    }
}
