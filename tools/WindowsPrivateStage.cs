using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;

public static class PrivateStage {
    const uint DirectoryFlags = 0x02000000 | 0x00200000; // backup semantics, open reparse point
    const uint ReadAttributes = 0x80, Delete = 0x10000;
    const uint ShareRead = 1, OpenExisting = 3;
    const uint CaseInsensitive = 0x40, CreateNew = 2, Synchronize = 0x100000;
    const uint DirectoryFile = 1, SynchronousNonalert = 0x20;
    const int FileDispositionInfo = 4;

    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
    static extern SafeFileHandle CreateFile(string name, uint access, uint share, IntPtr security,
        uint creation, uint flags, IntPtr template);

    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool SetFileInformationByHandle(SafeFileHandle file, int kind, ref byte value, uint size);

    static SafeFileHandle PinDirectory(string path) {
        var handle = CreateFile(path, ReadAttributes, ShareRead,
            IntPtr.Zero, OpenExisting, DirectoryFlags, IntPtr.Zero);
        if (handle.IsInvalid) throw new Win32Exception(Marshal.GetLastWin32Error());
        try {
            var attributes = File.GetAttributes(path);
            if ((attributes & (FileAttributes.ReparsePoint | FileAttributes.Directory)) != FileAttributes.Directory)
                throw new IOException("Pin staging requires ordinary directories on the resolved path.");
            return handle;
        } catch { handle.Dispose(); throw; }
    }

    [StructLayout(LayoutKind.Sequential)]
    struct UnicodeString { public ushort Length, MaximumLength; public IntPtr Buffer; }
    [StructLayout(LayoutKind.Sequential)]
    struct ObjectAttributes {
        public int Length;
        public IntPtr RootDirectory, ObjectName;
        public uint Attributes;
        public IntPtr SecurityDescriptor, SecurityQualityOfService;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct IoStatus { public IntPtr Status; public UIntPtr Information; }
    [DllImport("ntdll.dll")]
    static extern int NtCreateFile(out SafeFileHandle handle, uint access, ref ObjectAttributes attributes,
        out IoStatus result, IntPtr allocationSize, uint fileAttributes, uint share, uint disposition,
        uint options, IntPtr extendedAttributes, uint extendedAttributesLength);
    [DllImport("ntdll.dll")]
    static extern uint RtlNtStatusToDosError(int status);

    // FILE_CREATE relative to the pinned parent returns the directory handle in
    // the same operation that installs the private ACL, without a reopen by name.
    static SafeFileHandle CreateStage(SafeFileHandle parent, string leaf, DirectorySecurity acl) {
        var name = new UnicodeString { Length = checked((ushort)(leaf.Length * 2)),
            MaximumLength = checked((ushort)((leaf.Length + 1) * 2)), Buffer = Marshal.StringToHGlobalUni(leaf) };
        var nativeName = Marshal.AllocHGlobal(Marshal.SizeOf(typeof(UnicodeString)));
        var descriptor = GCHandle.Alloc(acl.GetSecurityDescriptorBinaryForm(), GCHandleType.Pinned);
        try {
            Marshal.StructureToPtr(name, nativeName, false);
            var attributes = new ObjectAttributes { Length = Marshal.SizeOf(typeof(ObjectAttributes)),
                RootDirectory = parent.DangerousGetHandle(), ObjectName = nativeName, Attributes = CaseInsensitive,
                SecurityDescriptor = descriptor.AddrOfPinnedObject() };
            SafeFileHandle stage;
            IoStatus result;
            int status = NtCreateFile(out stage, ReadAttributes | Delete | Synchronize, ref attributes,
                out result, IntPtr.Zero, 0, ShareRead, CreateNew, DirectoryFile | SynchronousNonalert, IntPtr.Zero, 0);
            if (status < 0) { if (stage != null) stage.Dispose(); throw new Win32Exception((int)RtlNtStatusToDosError(status)); }
            return stage;
        } finally {
            descriptor.Free();
            Marshal.FreeHGlobal(nativeName);
            Marshal.FreeHGlobal(name.Buffer);
        }
    }

    static void ClearContents(string path) {
        foreach (string child in Directory.EnumerateFileSystemEntries(path)) {
            var attr = File.GetAttributes(child);
            if ((attr & FileAttributes.Directory) != 0) {
                if ((attr & FileAttributes.ReparsePoint) == 0) ClearContents(child);
                Directory.Delete(child);
            } else { File.Delete(child); }
        }
    }

    public static void Run(string directory) {
        var ancestors = new Stack<DirectoryInfo>();
        for (var parent = Directory.GetParent(directory); parent != null; parent = parent.Parent)
            ancestors.Push(parent);
        var handles = new Stack<SafeFileHandle>();
        try {
            foreach (var parent in ancestors) handles.Push(PinDirectory(parent.FullName));
            var user = WindowsIdentity.GetCurrent().User;
            var security = new DirectorySecurity();
            security.SetOwner(user);
            security.SetAccessRuleProtection(true, false);
            security.AddAccessRule(new FileSystemAccessRule(user, FileSystemRights.FullControl,
                InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit,
                PropagationFlags.None, AccessControlType.Allow));
            using (var stage = CreateStage(handles.Peek(), Path.GetFileName(directory), security)) {
                Console.WriteLine("ready");
                Console.Out.Flush();
                Console.In.ReadLine();
                ClearContents(directory);
                // Retire the same directory object while its ancestors are still pinned.
                byte remove = 1;
                if (!SetFileInformationByHandle(stage, FileDispositionInfo, ref remove, 1))
                    throw new Win32Exception(Marshal.GetLastWin32Error());
            }
        } finally {
            while (handles.Count > 0) handles.Pop().Dispose();
        }
    }
}
