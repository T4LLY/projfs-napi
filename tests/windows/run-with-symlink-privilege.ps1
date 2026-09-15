param([switch]$StatusOnly)

$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

public static class ProjfsTestTokenPrivileges
{
    private const uint TokenAdjustPrivileges = 0x0020;
    private const uint TokenQuery = 0x0008;
    private const uint SePrivilegeEnabled = 0x00000002;
    private const int ErrorInsufficientBuffer = 122;
    private const int TokenPrivilegesClass = 3;

    [StructLayout(LayoutKind.Sequential)]
    private struct Luid
    {
        internal uint LowPart;
        internal int HighPart;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct LuidAndAttributes
    {
        internal Luid Luid;
        internal uint Attributes;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct TokenPrivileges
    {
        internal uint PrivilegeCount;
        internal LuidAndAttributes Privileges;
    }

    [DllImport("kernel32.dll")]
    private static extern IntPtr GetCurrentProcess();

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseHandle(IntPtr handle);

    [DllImport("advapi32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool OpenProcessToken(
        IntPtr processHandle,
        uint desiredAccess,
        out IntPtr tokenHandle);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool LookupPrivilegeValue(
        string systemName,
        string name,
        out Luid luid);

    [DllImport("advapi32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetTokenInformation(
        IntPtr tokenHandle,
        int tokenInformationClass,
        IntPtr tokenInformation,
        uint tokenInformationLength,
        out uint returnLength);

    [DllImport("advapi32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool AdjustTokenPrivileges(
        IntPtr tokenHandle,
        [MarshalAs(UnmanagedType.Bool)] bool disableAllPrivileges,
        ref TokenPrivileges newState,
        uint bufferLength,
        IntPtr previousState,
        IntPtr returnLength);

    private static bool SameLuid(Luid left, Luid right)
    {
        return left.LowPart == right.LowPart && left.HighPart == right.HighPart;
    }

    private static bool TryReadPrivilege(
        IntPtr tokenHandle,
        Luid target,
        out uint attributes)
    {
        uint requiredLength;
        GetTokenInformation(
            tokenHandle,
            TokenPrivilegesClass,
            IntPtr.Zero,
            0,
            out requiredLength);

        var sizeError = Marshal.GetLastWin32Error();
        if (requiredLength == 0 || sizeError != ErrorInsufficientBuffer)
        {
            throw new Win32Exception(sizeError, "GetTokenInformation size query failed");
        }

        var buffer = Marshal.AllocHGlobal(checked((int)requiredLength));
        try
        {
            if (!GetTokenInformation(
                tokenHandle,
                TokenPrivilegesClass,
                buffer,
                requiredLength,
                out requiredLength))
            {
                throw new Win32Exception(
                    Marshal.GetLastWin32Error(),
                    "GetTokenInformation(TokenPrivileges) failed");
            }

            var privilegeCount = unchecked((uint)Marshal.ReadInt32(buffer));
            var entryOffset = sizeof(uint);
            var entrySize = Marshal.SizeOf(typeof(LuidAndAttributes));

            for (uint index = 0; index < privilegeCount; index++)
            {
                var entryPointer = IntPtr.Add(buffer, checked(entryOffset + ((int)index * entrySize)));
                var entry = (LuidAndAttributes)Marshal.PtrToStructure(
                    entryPointer,
                    typeof(LuidAndAttributes));
                if (SameLuid(entry.Luid, target))
                {
                    attributes = entry.Attributes;
                    return true;
                }
            }

            attributes = 0;
            return false;
        }
        finally
        {
            Marshal.FreeHGlobal(buffer);
        }
    }

    public static int Status(string privilegeName)
    {
        IntPtr tokenHandle;
        if (!OpenProcessToken(GetCurrentProcess(), TokenQuery, out tokenHandle))
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), "OpenProcessToken failed");
        }

        try
        {
            Luid luid;
            if (!LookupPrivilegeValue(null, privilegeName, out luid))
            {
                throw new Win32Exception(
                    Marshal.GetLastWin32Error(),
                    "LookupPrivilegeValue failed for " + privilegeName);
            }

            uint attributes;
            if (!TryReadPrivilege(tokenHandle, luid, out attributes))
            {
                return 0;
            }
            return (attributes & SePrivilegeEnabled) != 0 ? 2 : 1;
        }
        finally
        {
            CloseHandle(tokenHandle);
        }
    }

    public static void Enable(string privilegeName)
    {
        IntPtr tokenHandle;
        if (!OpenProcessToken(
            GetCurrentProcess(),
            TokenAdjustPrivileges | TokenQuery,
            out tokenHandle))
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), "OpenProcessToken failed");
        }

        try
        {
            Luid luid;
            if (!LookupPrivilegeValue(null, privilegeName, out luid))
            {
                throw new Win32Exception(
                    Marshal.GetLastWin32Error(),
                    "LookupPrivilegeValue failed for " + privilegeName);
            }

            uint beforeAttributes;
            var presentBefore = TryReadPrivilege(tokenHandle, luid, out beforeAttributes);
            Console.WriteLine(
                "SYMLINK_PRIVILEGE before present={0} enabled={1} attributes=0x{2:X8} luid={3:X8}:{4:X8}",
                presentBefore,
                presentBefore && (beforeAttributes & SePrivilegeEnabled) != 0,
                beforeAttributes,
                unchecked((uint)luid.HighPart),
                luid.LowPart);

            if (!presentBefore)
            {
                throw new InvalidOperationException(
                    "The current process token does not contain " + privilegeName);
            }

            if ((beforeAttributes & SePrivilegeEnabled) == 0)
            {
                var privileges = new TokenPrivileges
                {
                    PrivilegeCount = 1,
                    Privileges = new LuidAndAttributes
                    {
                        Luid = luid,
                        Attributes = SePrivilegeEnabled,
                    },
                };

                if (!AdjustTokenPrivileges(
                    tokenHandle,
                    false,
                    ref privileges,
                    0,
                    IntPtr.Zero,
                    IntPtr.Zero))
                {
                    throw new Win32Exception(
                        Marshal.GetLastWin32Error(),
                        "AdjustTokenPrivileges failed for " + privilegeName);
                }
            }

            uint afterAttributes;
            var presentAfter = TryReadPrivilege(tokenHandle, luid, out afterAttributes);
            var enabledAfter = presentAfter && (afterAttributes & SePrivilegeEnabled) != 0;
            Console.WriteLine(
                "SYMLINK_PRIVILEGE after present={0} enabled={1} attributes=0x{2:X8}",
                presentAfter,
                enabledAfter,
                afterAttributes);

            if (!enabledAfter)
            {
                throw new InvalidOperationException(
                    "AdjustTokenPrivileges returned but " + privilegeName + " is still disabled");
            }
        }
        finally
        {
            CloseHandle(tokenHandle);
        }
    }
}
'@

if ($StatusOnly) {
    switch ([ProjfsTestTokenPrivileges]::Status('SeCreateSymbolicLinkPrivilege')) {
        0 { Write-Output 'absent' }
        1 { Write-Output 'disabled' }
        2 { Write-Output 'enabled' }
        default { throw 'unexpected symbolic-link privilege state' }
    }
    exit 0
}

[ProjfsTestTokenPrivileges]::Enable('SeCreateSymbolicLinkPrivilege')

# Keep this launcher outside npm until after the privilege is enabled. The Windows
# integration runner intentionally resolves npm from npm_execpath, so start npm as
# a child of this process rather than invoking run.mjs directly.
$npm = (Get-Command npm.cmd -ErrorAction Stop).Source
$projectRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path

Push-Location $projectRoot
try {
    & $npm 'run' 'test:windows' '--' '--require-symlink-privilege'
    $exitCode = $LASTEXITCODE
}
finally {
    Pop-Location
}

exit $exitCode
