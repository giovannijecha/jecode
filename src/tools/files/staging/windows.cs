// An owned Windows file-replacement adapter. Stdin is exactly the declared
// number of file bytes, then one commit byte (1), or EOF to discard the stage.
// Stdout has one status after preparation, one after flush, one after commit.
using Microsoft.Win32.SafeHandles;
using System;
using System.ComponentModel;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;

public static class JecodeFileReplace {
    const uint ReadControl = 0x20000, WriteDac = 0x40000, Delete = 0x10000, GenericWrite = 0x40000000;
    const uint ReadAttributes = 0x80, OpenReparsePoint = 0x00200000, Normal = 0x80;
    const uint ShareAll = 7, CreateNew = 1, OpenExisting = 3;
    const uint OwnerGroupDacl = 7, ProtectedDacl = 0x80000004, UnprotectedDacl = 0x20000004;
    const int FileObject = 1, AclSizeInformation = 2;
    // SE_DACL_PRESENT, AUTO_INHERIT_REQ, AUTO_INHERITED, PROTECTED.
    const ushort DaclControl = 0x1504;
    const int FileRenameInfo = 3, FileDispositionInfo = 4, FileAttributeTagInfo = 9, FileIdInfo = 18;

    [StructLayout(LayoutKind.Sequential)]
    struct SecurityAttributes { public uint Size; public IntPtr Descriptor; public int Inherit; }
    [StructLayout(LayoutKind.Sequential)]
    struct AclSize { public uint Count, Used, Free; }
    [StructLayout(LayoutKind.Sequential)]
    struct AttributeTag { public uint Attributes, Tag; }
    [StructLayout(LayoutKind.Sequential)]
    struct FileId { public ulong Volume, Low, High; }
    [StructLayout(LayoutKind.Sequential)]
    struct RenameHeader { public uint Replace; public IntPtr Directory; public uint NameBytes; public ushort Name; }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    static extern SafeFileHandle CreateFileW(string path, uint access, uint share, ref SecurityAttributes security, uint disposition, uint flags, IntPtr template);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool GetFileInformationByHandleEx(SafeFileHandle file, int kind, out AttributeTag data, uint length);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool GetFileInformationByHandleEx(SafeFileHandle file, int kind, out FileId data, uint length);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool SetFileInformationByHandle(SafeFileHandle file, int kind, IntPtr data, uint length);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool SetFileInformationByHandle(SafeFileHandle file, int kind, ref byte data, uint length);
    [DllImport("kernel32.dll")]
    static extern IntPtr LocalFree(IntPtr pointer);
    [DllImport("advapi32.dll")]
    static extern uint GetSecurityInfo(SafeFileHandle file, int kind, uint info, out IntPtr owner, out IntPtr group, out IntPtr dacl, IntPtr sacl, out IntPtr descriptor);
    [DllImport("advapi32.dll")]
    static extern uint SetSecurityInfo(SafeFileHandle file, int kind, uint info, IntPtr owner, IntPtr group, IntPtr dacl, IntPtr sacl);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool GetSecurityDescriptorControl(IntPtr descriptor, out ushort control, out uint revision);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool GetAclInformation(IntPtr acl, out AclSize data, uint length, int kind);
    [DllImport("advapi32.dll")]
    static extern bool EqualSid(IntPtr left, IntPtr right);

    sealed class Security : IDisposable {
        public IntPtr Descriptor;
        IntPtr owner, group, dacl;

        public static Security Read(SafeFileHandle file) {
            var security = new Security();
            uint error = GetSecurityInfo(file, FileObject, OwnerGroupDacl,
                out security.owner, out security.group, out security.dacl, IntPtr.Zero, out security.Descriptor);
            if (error == 0 && security.Descriptor != IntPtr.Zero && security.owner != IntPtr.Zero && security.group != IntPtr.Zero)
                return security;
            security.Dispose();
            if (error != 0) throw new Win32Exception((int)error, "Could not read the file ACL: " + new Win32Exception((int)error).Message);
            throw new IOException("Windows did not return a file security descriptor with an owner and group");
        }

        public void Dispose() {
            if (Descriptor != IntPtr.Zero) LocalFree(Descriptor);
            Descriptor = IntPtr.Zero;
        }

        ushort Control() {
            ushort control;
            uint revision;
            Check(GetSecurityDescriptorControl(Descriptor, out control, out revision));
            return (ushort)(control & DaclControl);
        }

        byte[] Acl() {
            // Null DACL and zero ACEs have different access semantics.
            if (dacl == IntPtr.Zero) return null;
            AclSize size;
            Check(GetAclInformation(dacl, out size, 12, AclSizeInformation));
            var bytes = new byte[size.Used];
            Marshal.Copy(dacl, bytes, 0, bytes.Length);
            return bytes;
        }

        public bool Matches(Security other) {
            if (!EqualSid(owner, other.owner) || !EqualSid(group, other.group) || Control() != other.Control()) return false;
            byte[] a = Acl(), b = other.Acl();
            if (a == null || b == null) return a == b;
            if (a.Length != b.Length) return false;
            for (int i = 0; i < a.Length; ++i) if (a[i] != b[i]) return false;
            return true;
        }

        public void SetDacl(SafeFileHandle file) {
            uint info = (Control() & 0x1000) != 0 ? ProtectedDacl : UnprotectedDacl;
            uint error = SetSecurityInfo(file, FileObject, info, IntPtr.Zero, IntPtr.Zero, dacl, IntPtr.Zero);
            if (error != 0) throw new Win32Exception((int)error);
        }
    }

    static void Check(bool success) {
        if (!success) throw new Win32Exception(Marshal.GetLastWin32Error());
    }

    static SafeFileHandle Open(string path, uint access, uint share, uint disposition, uint flags, IntPtr descriptor) {
        var attributes = new SecurityAttributes {
            Size = (uint)Marshal.SizeOf(typeof(SecurityAttributes)), Descriptor = descriptor, Inherit = 0,
        };
        var file = CreateFileW(path, access, share, ref attributes, disposition, flags, IntPtr.Zero);
        if (file.IsInvalid) {
            int error = Marshal.GetLastWin32Error();
            file.Dispose();
            throw new Win32Exception(error);
        }
        return file;
    }

    static SafeFileHandle OpenTarget(string path) {
        var file = Open(path, ReadControl | ReadAttributes, ShareAll, OpenExisting, OpenReparsePoint, IntPtr.Zero);
        try {
            AttributeTag tag;
            Check(GetFileInformationByHandleEx(file, FileAttributeTagInfo, out tag, 8));
            if ((tag.Attributes & 0x411) != 0) // REPARSE_POINT, DIRECTORY, READONLY
                throw new IOException("The file changed or is no longer an ordinary writable file");
            return file;
        } catch { file.Dispose(); throw; }
    }

    static FileId Id(SafeFileHandle file) {
        FileId id;
        Check(GetFileInformationByHandleEx(file, FileIdInfo, out id, 24));
        return id;
    }

    static void VerifyStage(SafeFileHandle stage, Security expected) {
        if (expected != null) using (var actual = Security.Read(stage)) {
            if (!expected.Matches(actual)) throw new IOException("Could not preserve the file ACL and its inheritance");
        }
    }

    static void Rename(SafeFileHandle stage, string target, bool replace) {
        int offset = Marshal.OffsetOf(typeof(RenameHeader), "Name").ToInt32();
        int nameBytes = checked(target.Length * 2);
        int length = Math.Max(offset + nameBytes + 2, Marshal.SizeOf(typeof(RenameHeader)));
        IntPtr buffer = Marshal.AllocHGlobal(length);
        try {
            var header = new RenameHeader { Replace = replace ? 1u : 0u, NameBytes = (uint)nameBytes };
            Marshal.StructureToPtr(header, buffer, false);
            // Copy UTF-16 code units verbatim, not a converted filename.
            var name = target.ToCharArray();
            Marshal.Copy(name, 0, IntPtr.Add(buffer, offset), name.Length);
            Marshal.WriteInt16(buffer, offset + nameBytes, 0);
            Check(SetFileInformationByHandle(stage, FileRenameInfo, buffer, (uint)length));
        } finally { Marshal.FreeHGlobal(buffer); }
    }

    static void Replace(string target, string temporary, bool existing, ulong length, Stream input) {
        FileId originalId = new FileId();
        // Sample by handle, with no fall-back to the directory's default ACL.
        using (var original = existing ? OpenTarget(target) : null)
        using (var security = existing ? Security.Read(original) : null) {
            if (existing) originalId = Id(original);
            // Share no data access from the first byte through the rename.
            using (var stage = Open(temporary, GenericWrite | Delete | (existing ? WriteDac : 0), 0, CreateNew, Normal,
                                  existing ? security.Descriptor : IntPtr.Zero)) {
                bool committed = false;
                FileStream output = null;
                try {
                    // Creation can normalize the inheritance control bits. Give
                    // SetSecurityInfo a chance to reproduce them on the empty
                    // file, then require an exact match before reading text.
                    if (existing) using (var actual = Security.Read(stage)) {
                        if (!security.Matches(actual)) security.SetDacl(stage);
                    }
                    VerifyStage(stage, security);
                    Console.WriteLine("OK");
                    output = new FileStream(stage, FileAccess.Write, 65536, false);
                    var block = new byte[65536];
                    while (length != 0) {
                        int count = input.Read(block, 0, (int)Math.Min(length, (ulong)block.Length));
                        if (count == 0) return; // the caller cancelled or exited
                        output.Write(block, 0, count);
                        length -= (uint)count;
                    }
                    output.Flush(true);
                    Console.WriteLine("OK");
                    if (input.ReadByte() != 1) return;
                    VerifyStage(stage, security);
                    if (existing) {
                        using (var live = OpenTarget(target))
                        using (var current = Security.Read(live)) {
                            FileId id = Id(live);
                            if (id.Volume != originalId.Volume || id.Low != originalId.Low || id.High != originalId.High || !security.Matches(current))
                                throw new IOException("The file or its ACL changed while staging; read it and retry");
                        }
                        original.Dispose();
                    }
                    // Rename the open stage, not a second lookup of its name.
                    // Windows does not combine the ACL recheck with the rename.
                    // A new name never overwrites a late-arriving target.
                    Rename(stage, target, existing);
                    committed = true;
                } finally {
                    if (!committed) {
                        byte delete = 1;
                        SetFileInformationByHandle(stage, FileDispositionInfo, ref delete, 1);
                    }
                    if (output != null) output.Dispose();
                }
            }
        }
        Console.WriteLine("OK");
    }

    public static int Main(string[] args) {
        Console.OutputEncoding = new UTF8Encoding(false);
        if (args.Length != 4) return 2;
        try {
            Replace(args[0], args[1], args[2] == "existing", UInt64.Parse(args[3], CultureInfo.InvariantCulture), Console.OpenStandardInput());
            return 0;
        } catch (Exception error) {
            Console.WriteLine("ERR " + error.Message.Replace('\r', ' ').Replace('\n', ' '));
            return 1;
        }
    }
}
