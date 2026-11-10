# Writes Pilot's version info (and icon, if given) into pilot.exe. The exe is CEF's bootstrap.exe
# renamed, which otherwise shows "CEF Bootstrap Application" in Task Manager and file properties.
# Usage: stamp-exe.ps1 -Exe target\bundle\pilot.exe -Version 0.0.1-dev.20261110.1941 [-Icon x.ico]
param(
    [Parameter(Mandatory = $true)] [string] $Exe,
    [Parameter(Mandatory = $true)] [string] $Version,
    [string] $Icon
)
$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;

public static class PilotStamp {
    delegate bool EnumLangProc(IntPtr module, IntPtr type, IntPtr name, ushort lang, IntPtr param);
    delegate bool EnumNameProc(IntPtr module, IntPtr type, IntPtr name, IntPtr param);

    [DllImport("kernel32", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern IntPtr LoadLibraryEx(string path, IntPtr file, uint flags);
    [DllImport("kernel32", SetLastError = true)]
    static extern bool FreeLibrary(IntPtr module);
    [DllImport("kernel32", SetLastError = true)]
    static extern bool EnumResourceLanguages(IntPtr module, IntPtr type, IntPtr name, EnumLangProc proc, IntPtr param);
    [DllImport("kernel32", SetLastError = true)]
    static extern bool EnumResourceNames(IntPtr module, IntPtr type, EnumNameProc proc, IntPtr param);
    [DllImport("kernel32", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern IntPtr BeginUpdateResource(string path, bool deleteExisting);
    [DllImport("kernel32", SetLastError = true)]
    static extern bool UpdateResource(IntPtr update, IntPtr type, IntPtr name, ushort lang, byte[] data, uint size);
    [DllImport("kernel32", SetLastError = true)]
    static extern bool EndUpdateResource(IntPtr update, bool discard);

    static readonly IntPtr RT_ICON = (IntPtr)3;
    static readonly IntPtr RT_GROUP_ICON = (IntPtr)14;
    static readonly IntPtr RT_VERSION = (IntPtr)16;
    const ushort LANG_EN_US = 0x0409;
    const ushort CP_UNICODE = 0x04B0;

    // Existing resource of a type: name (integer id, or a copied string) + language.
    class Existing { public IntPtr Type; public object Name; public ushort Lang; }

    static List<Existing> List(string exe, IntPtr[] types) {
        var found = new List<Existing>();
        IntPtr module = LoadLibraryEx(exe, IntPtr.Zero, 0x2 /* LOAD_LIBRARY_AS_DATAFILE */);
        if (module == IntPtr.Zero) throw new Win32Exception();
        try {
            foreach (IntPtr type in types) {
                var names = new List<IntPtr>();
                EnumNameProc onName = delegate(IntPtr m, IntPtr t, IntPtr n, IntPtr p) { names.Add(n); return true; };
                EnumResourceNames(module, type, onName, IntPtr.Zero);
                GC.KeepAlive(onName);
                foreach (IntPtr n in names) {
                    object name = ((ulong)n.ToInt64() >> 16) == 0 ? (object)(int)n.ToInt64() : Marshal.PtrToStringUni(n);
                    IntPtr t2 = type;
                    EnumLangProc onLang = delegate(IntPtr m, IntPtr t, IntPtr nn, ushort lang, IntPtr p) {
                        found.Add(new Existing { Type = t2, Name = name, Lang = lang }); return true;
                    };
                    EnumResourceLanguages(module, type, n, onLang, IntPtr.Zero);
                    GC.KeepAlive(onLang);
                }
            }
        } finally { FreeLibrary(module); }
        return found;
    }

    static void Put(IntPtr update, IntPtr type, object name, ushort lang, byte[] data) {
        IntPtr ptr = name is int ? (IntPtr)(int)name : Marshal.StringToHGlobalUni((string)name);
        try {
            if (!UpdateResource(update, type, ptr, lang, data, data == null ? 0u : (uint)data.Length))
                throw new Win32Exception();
        } finally { if (!(name is int)) Marshal.FreeHGlobal(ptr); }
    }

    public static void Stamp(string exe, ushort[] numeric, IDictionary<string, string> strings, string ico) {
        var types = ico == null ? new[] { RT_VERSION } : new[] { RT_VERSION, RT_GROUP_ICON, RT_ICON };
        List<Existing> old = List(exe, types);

        IntPtr update = BeginUpdateResource(exe, false);
        if (update == IntPtr.Zero) throw new Win32Exception();
        foreach (Existing e in old) Put(update, e.Type, e.Name, e.Lang, null);
        Put(update, RT_VERSION, 1, LANG_EN_US, VersionInfo(numeric, strings));
        if (ico != null) {
            // .ico = ICONDIR + 16-byte entries with file offsets; RT_GROUP_ICON = same header +
            // 14-byte entries whose last field is the RT_ICON id instead of the offset.
            byte[] file = File.ReadAllBytes(ico);
            int count = BitConverter.ToUInt16(file, 4);
            var group = new MemoryStream();
            var g = new BinaryWriter(group);
            g.Write(file, 0, 6);
            for (int i = 0; i < count; i++) {
                int at = 6 + 16 * i;
                int size = BitConverter.ToInt32(file, at + 8), offset = BitConverter.ToInt32(file, at + 12);
                byte[] image = new byte[size];
                Array.Copy(file, offset, image, 0, size);
                Put(update, RT_ICON, i + 1, LANG_EN_US, image);
                g.Write(file, at, 12);
                g.Write((ushort)(i + 1));
            }
            Put(update, RT_GROUP_ICON, 1, LANG_EN_US, group.ToArray());
        }
        if (!EndUpdateResource(update, false)) throw new Win32Exception();
    }

    // VS_VERSIONINFO: nested blocks of {wLength, wValueLength, wType, key, pad, value, pad, children}.
    static byte[] Block(string key, byte[] value, bool text, int valueLength, params byte[][] children) {
        var ms = new MemoryStream();
        var w = new BinaryWriter(ms);
        w.Write((ushort)0);
        w.Write((ushort)valueLength);
        w.Write((ushort)(text ? 1 : 0));
        w.Write(Encoding.Unicode.GetBytes(key + "\0"));
        if (value != null) { Pad(w); w.Write(value); }
        foreach (byte[] child in children) { Pad(w); w.Write(child); }
        byte[] bytes = ms.ToArray();
        BitConverter.GetBytes((ushort)bytes.Length).CopyTo(bytes, 0);
        return bytes;
    }

    static void Pad(BinaryWriter w) {
        while (w.BaseStream.Position % 4 != 0) w.Write((byte)0);
    }

    static byte[] VersionInfo(ushort[] v, IDictionary<string, string> strings) {
        var fixedInfo = new MemoryStream();
        var f = new BinaryWriter(fixedInfo);
        uint ms = ((uint)v[0] << 16) | v[1], ls = ((uint)v[2] << 16) | v[3];
        f.Write(0xFEEF04BDu);   // signature
        f.Write(0x00010000u);   // struct version
        f.Write(ms); f.Write(ls);   // file version
        f.Write(ms); f.Write(ls);   // product version
        f.Write(0x3Fu);         // flags mask
        f.Write(0u);            // flags
        f.Write(0x00040004u);   // VOS_NT_WINDOWS32
        f.Write(1u);            // VFT_APP
        f.Write(0u);            // subtype
        f.Write(0u); f.Write(0u);   // date

        var table = new List<byte[]>();
        foreach (var kv in strings) {
            byte[] s = Encoding.Unicode.GetBytes(kv.Value + "\0");
            table.Add(Block(kv.Key, s, true, kv.Value.Length + 1));
        }
        byte[] translation = new byte[4];
        BitConverter.GetBytes(LANG_EN_US).CopyTo(translation, 0);
        BitConverter.GetBytes(CP_UNICODE).CopyTo(translation, 2);

        return Block("VS_VERSION_INFO", fixedInfo.ToArray(), false, 52,
            Block("StringFileInfo", null, true, 0,
                Block(LANG_EN_US.ToString("X4") + CP_UNICODE.ToString("X4"), null, true, 0, table.ToArray())),
            Block("VarFileInfo", null, true, 0,
                Block("Translation", translation, false, 4)));
    }
}
'@

# "0.0.1-dev.20261110.1941" -> 0.0.1.0 for the numeric fields, the full string for the text ones.
$core = ($Version -split '-')[0].Split('.') | ForEach-Object { [uint16]$_ }
$parts = @($core) + @(0, 0, 0, 0)
$numeric = [uint16[]]$parts[0..3]
$strings = [ordered]@{
    CompanyName      = 'Pilot'
    FileDescription  = 'Pilot'
    FileVersion      = $Version
    InternalName     = 'pilot'
    LegalCopyright   = "$([char]0xA9) $((Get-Date).Year) Pilot"   # (c); the file is read as ANSI by PS 5.1
    OriginalFilename = 'pilot.exe'
    ProductName      = 'Pilot'
    ProductVersion   = $Version
}
$path = (Resolve-Path $Exe).Path
$dict = New-Object 'System.Collections.Generic.Dictionary[string,string]'
foreach ($k in $strings.Keys) { $dict[$k] = $strings[$k] }
$ico = $null
if ($Icon) { $ico = (Resolve-Path $Icon).Path }
[PilotStamp]::Stamp($path, $numeric, $dict, $ico)

$info = (Get-Item $path).VersionInfo
if ($info.FileDescription -ne 'Pilot' -or $info.FileVersion -ne $Version) {
    throw "stamp check failed: '$($info.FileDescription)' '$($info.FileVersion)'"
}
$what = if ($ico) { ' + icon' } else { '' }
Write-Host "[stamp] $path : $($info.FileDescription) $($info.FileVersion)$what"
