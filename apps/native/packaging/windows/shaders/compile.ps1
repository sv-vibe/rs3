# usage: compile.ps1 <folder with GPUI's shaders.hlsl>
# Compiles GPUI's shaders into that folder, on any Windows. It makes the same calls into the same
# system library as the fxc.exe that gpui_renderer_d3d11's build.rs runs, so it needs no SDK.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$Folder = (Resolve-Path $Folder).Path
Add-Type -TypeDefinition @"
using System;
using System.IO;
using System.Runtime.InteropServices;
public static class Shader {
  [ComImport, Guid("8BA5FB08-5195-40e2-AC58-0D989C3A0102"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  public interface Blob { [PreserveSig] IntPtr Data(); [PreserveSig] IntPtr Size(); }
  [DllImport("d3dcompiler_47.dll", CharSet = CharSet.Ansi)]
  static extern int D3DCompile(byte[] source, IntPtr size, string name, IntPtr defines, IntPtr include, string entry, string target, uint flags, uint effectFlags, out Blob code, out Blob errors);
  static byte[] Bytes(Blob blob) {
    var bytes = new byte[(long)blob.Size()];
    Marshal.Copy(blob.Data(), bytes, 0, bytes.Length);
    return bytes;
  }
  public static void Compile(string file, string entry, string target, string output) {
    const uint optimizationLevel3 = 1u << 15;
    var source = File.ReadAllBytes(file);
    Blob code, errors;
    int result = D3DCompile(source, (IntPtr)source.Length, file, IntPtr.Zero, IntPtr.Zero, entry, target, optimizationLevel3, 0, out code, out errors);
    if (result != 0) throw new Exception(entry + ": " + (errors == null ? result.ToString("x") : System.Text.Encoding.ASCII.GetString(Bytes(errors))));
    File.WriteAllBytes(output, Bytes(code));
  }
}
"@
foreach ($module in 'quad', 'opaque_quad', 'shadow', 'path_tile', 'underline', 'monochrome_sprite', 'subpixel_sprite', 'polychrome_sprite') {
  foreach ($stage in @('vertex', 'vs'), @('fragment', 'ps')) {
    [Shader]::Compile("$Folder\shaders.hlsl", "${module}_$($stage[0])", "$($stage[1])_4_1", "$Folder\${module}_$($stage[1]).cso")
  }
}
