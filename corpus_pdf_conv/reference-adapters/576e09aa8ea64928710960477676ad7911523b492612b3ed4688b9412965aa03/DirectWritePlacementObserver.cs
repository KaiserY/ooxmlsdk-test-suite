using System;
using System.IO;
using System.Text;
using System.Text.Json;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Threading;

// Observation only: DirectWrite public vtable slots, thread hardware breakpoints.
public sealed class DirectWritePlacementObserver {
 [DllImport("kernel32.dll",SetLastError=true)] static extern bool DebugActiveProcess(uint pid);
 [DllImport("kernel32.dll",SetLastError=true)] static extern bool DebugActiveProcessStop(uint pid);
 [DllImport("kernel32.dll")] static extern bool DebugSetProcessKillOnExit(bool value);
 [DllImport("kernel32.dll",SetLastError=true)] static extern bool WaitForDebugEvent(IntPtr e,uint ms);
 [DllImport("kernel32.dll",SetLastError=true)] static extern bool ContinueDebugEvent(uint pid,uint tid,uint status);
 [DllImport("kernel32.dll",SetLastError=true)] static extern bool DebugBreakProcess(IntPtr process);
 [DllImport("kernel32.dll",SetLastError=true)] static extern IntPtr OpenProcess(uint access,bool inherit,uint pid);
 [DllImport("kernel32.dll",SetLastError=true)] static extern IntPtr OpenThread(uint access,bool inherit,uint tid);
 [DllImport("kernel32.dll",SetLastError=true)] static extern bool GetThreadContext(IntPtr thread,IntPtr context);
 [DllImport("kernel32.dll",SetLastError=true)] static extern bool SetThreadContext(IntPtr thread,IntPtr context);
 [DllImport("kernel32.dll",SetLastError=true)] static extern bool ReadProcessMemory(IntPtr process,IntPtr address,byte[] data,UIntPtr length,out UIntPtr read);
 [DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)] static extern uint GetFinalPathNameByHandleW(IntPtr file,StringBuilder name,uint size,uint flags);
 [DllImport("kernel32.dll",SetLastError=true)] static extern UIntPtr VirtualQueryEx(IntPtr process,IntPtr address,byte[] info,UIntPtr length);
 [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd,out uint pid);
 const uint Handled=0x00010002, Unhandled=0x80010001;
 readonly uint pid; readonly string root; readonly Thread thread;
 readonly Dictionary<uint,IntPtr> threads=new Dictionary<uint,IntPtr>();
 readonly ulong[] addresses=new ulong[3];
 readonly string[] names={"GetGlyphPlacements","GetGdiCompatibleGlyphPlacements"};
 [DllImport("dwrite.dll")] static extern int DWriteCreateFactory(uint type,ref Guid iid,out IntPtr factory);
 [DllImport("kernel32.dll",CharSet=CharSet.Unicode)] static extern IntPtr GetModuleHandleW(string module);
 [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int CreateAnalyzer(IntPtr self,out IntPtr analyzer);
 readonly ulong[] analyzerRvas=new ulong[2]; readonly string analyzerHash;
 sealed class Placement {public ulong ret;public ulong[] args;public int slot;}
 readonly Dictionary<uint,Stack<Placement>> pending=new Dictionary<uint,Stack<Placement>>();
 IntPtr process; StreamWriter log; volatile bool stop; public volatile bool Ready;
 public Exception Failure; public int Captures, Saves; bool installed;
 public DirectWritePlacementObserver(uint p,string directory) {
  pid=p;root=directory;Directory.CreateDirectory(root);Guid guid=new Guid("b859ee5a-d838-4b5b-a2e8-1adc7d93db48");Marshal.ThrowExceptionForHR(DWriteCreateFactory(0,ref guid,out var factory));IntPtr analyzer=IntPtr.Zero;
  try{var fn=Marshal.GetDelegateForFunctionPointer<CreateAnalyzer>(Marshal.ReadIntPtr(Marshal.ReadIntPtr(factory),21*8));Marshal.ThrowExceptionForHR(fn(factory,out analyzer));ulong module=(ulong)GetModuleHandleW("dwrite.dll").ToInt64();for(int i=0;i<2;i++)analyzerRvas[i]=(ulong)Marshal.ReadInt64(Marshal.ReadIntPtr(analyzer),(8+i)*8)-module;string path=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.System),"dwrite.dll");analyzerHash=Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(path))).ToLowerInvariant();}
  finally{if(analyzer!=IntPtr.Zero)Marshal.Release(analyzer);Marshal.Release(factory);}thread=new Thread(Run);thread.IsBackground=true;
 }
 public void Start() {thread.Start();for(int i=0;i<300&&!Ready&&Failure==null;i++)Thread.Sleep(100);if(Failure!=null)throw Failure;if(!Ready)throw new Exception("Observer attach exceeded30s");}
 public void Finish() {if(!thread.IsAlive){if(Failure!=null)throw Failure;return;}stop=true;if(process!=IntPtr.Zero&&!DebugBreakProcess(process))throw new Exception("DebugBreakProcess "+Marshal.GetLastWin32Error());if(!thread.Join(15000))throw new Exception("Observer detach exceeded15s");if(Failure!=null)throw Failure;}
 void Log(object value) {log.WriteLine(JsonSerializer.Serialize(value));log.Flush();}
 byte[] Read(ulong address,int size) {var b=new byte[size];UIntPtr count;if(!ReadProcessMemory(process,new IntPtr(unchecked((long)address)),b,(UIntPtr)size,out count)||count.ToUInt64()!=(ulong)size)throw new Exception("ReadProcessMemory "+Marshal.GetLastWin32Error()+" at "+address.ToString("X"));return b;}
 static uint U32(byte[] b,int at)=>BitConverter.ToUInt32(b,at);
 static ulong U64(byte[] b,int at)=>BitConverter.ToUInt64(b,at);
 ulong Pointer(ulong at)=>U64(Read(at,8),0);
 IntPtr Context(IntPtr h,out IntPtr allocation) {allocation=Marshal.AllocHGlobal(1248);var c=new IntPtr((allocation.ToInt64()+15)&~15L);Marshal.Copy(new byte[1232],0,c,1232);Marshal.WriteInt32(c,48,0x10001f);if(!GetThreadContext(h,c)){Marshal.FreeHGlobal(allocation);throw new Exception("GetThreadContext "+Marshal.GetLastWin32Error());}return c;}
 static ulong Reg(IntPtr c,int at)=>(ulong)Marshal.ReadInt64(c,at);
 static void SetReg(IntPtr c,int at,ulong value)=>Marshal.WriteInt64(c,at,(long)value);
 void SaveContext(IntPtr h,IntPtr c) {if(!SetThreadContext(h,c))throw new Exception("SetThreadContext "+Marshal.GetLastWin32Error());}
 void Arm(IntPtr h) {IntPtr a;var c=Context(h,out a);try {for(int i=0;i<3;i++)SetReg(c,72+i*8,addresses[i]);SetReg(c,96,0);SetReg(c,104,0);SetReg(c,112,0x5);SaveContext(h,c);}finally{Marshal.FreeHGlobal(a);}}
 void Clear(IntPtr h) {IntPtr a;var c=Context(h,out a);try {for(int i=0;i<6;i++)SetReg(c,72+i*8,0);SaveContext(h,c);}finally{Marshal.FreeHGlobal(a);}}
 void Module(ulong address,IntPtr file){
  if(file==IntPtr.Zero||file==new IntPtr(-1))return;var sb=new StringBuilder(2048);GetFinalPathNameByHandleW(file,sb,2048,0);string path=sb.ToString();Log(new {kind="module",path,address});
  if(!path.EndsWith("dwrite.dll",StringComparison.OrdinalIgnoreCase))return;string hash=Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(path))).ToLowerInvariant();if(hash!=analyzerHash)throw new Exception("Remote DirectWrite differs from local public-vtable probe");for(int i=0;i<2;i++)addresses[i]=address+analyzerRvas[i];installed=true;foreach(var h in threads.Values)Arm(h);Log(new {kind="analyzer-vtable",path,hash,analyzerRvas,addresses});
 }
 bool Hit(uint tid){
  if(!installed)return false;var h=threads[tid];IntPtr a;var c=Context(h,out a);
  try{
   ulong ip=Reg(c,248),sp=Reg(c,152);
   ushort[] Shorts(ulong p,int count){if(p==0)return null;var b=Read(p,count*2);var v=new ushort[count];Buffer.BlockCopy(b,0,v,0,b.Length);return v;}
   float[] Floats(ulong p,int count){if(p==0)return null;var b=Read(p,count*4);var v=new float[count];Buffer.BlockCopy(b,0,v,0,b.Length);return v;}
   if(pending.TryGetValue(tid,out var stack)&&stack.Count>0&&ip==stack.Peek().ret){
    var p=stack.Pop();int hr=unchecked((int)Reg(c,120));int output=p.slot==0?17:20;int count=(int)p.args[7];
    Log(new {kind="placement-return",tid,api=names[p.slot],hr,advances=hr>=0?Floats(p.args[output],count):null,offsets=hr>=0?Floats(p.args[output+1],count*2):null});Saves++;
    SetReg(c,88,stack.Count>0?stack.Peek().ret:0);SetReg(c,112,stack.Count>0?0x15UL:0x5UL);
   }else if(ip==addresses[0]||ip==addresses[1]){
    int slot=ip==addresses[0]?0:1;ulong[] args=new ulong[slot==0?19:22];args[0]=Reg(c,128);args[1]=Reg(c,136);args[2]=Reg(c,184);args[3]=Reg(c,192);for(int i=4;i<args.Length;i++)args[i]=Pointer(sp+40+(ulong)(i-4)*8);
    int len=(int)args[4],count=(int)args[7];if(len<0||len>4096||count<0||count>8192)throw new Exception("Placement length out of range");
    if(!pending.TryGetValue(tid,out stack)){stack=new Stack<Placement>();pending[tid]=stack;}stack.Push(new Placement{ret=Pointer(sp),args=args,slot=slot});
    Log(new {kind="placement-entry",tid,api=names[slot],text=Encoding.Unicode.GetString(Read(args[1],len*2)),clusters=Shorts(args[2],len),glyphs=Shorts(args[5],count),em=BitConverter.ToSingle(BitConverter.GetBytes((uint)args[9]),0),pixels=slot==1?BitConverter.ToSingle(BitConverter.GetBytes((uint)args[10]),0):0,natural=slot==1?args[12]:0,rtl=args[slot==0?11:14],args});Captures++;
    SetReg(c,88,Pointer(sp));SetReg(c,112,0x15);
   }else return false;
   Marshal.WriteInt32(c,68,Marshal.ReadInt32(c,68)|0x10000);SetReg(c,104,0);SaveContext(h,c);return true;
  }finally{Marshal.FreeHGlobal(a);}
 }
 void Run() {
  IntPtr e=Marshal.AllocHGlobal(176);bool attached=false;uint activeTid=0;bool eventPending=false;
  try {
   log=new StreamWriter(Path.Combine(root,"events.jsonl"),false,new UTF8Encoding(false));process=OpenProcess(0x43A,false,pid);if(process==IntPtr.Zero)throw new Exception("OpenProcess "+Marshal.GetLastWin32Error());
   if(!DebugActiveProcess(pid))throw new Exception("DebugActiveProcess "+Marshal.GetLastWin32Error());attached=true;DebugSetProcessKillOnExit(false);Log(new {kind="attached",pid});
   while(true) {
    if(!WaitForDebugEvent(e,100))continue;
    eventPending=true;uint kind=(uint)Marshal.ReadInt32(e,0),tid=(uint)Marshal.ReadInt32(e,8);activeTid=tid;uint status=Handled;
    if(stop) {foreach(var h in threads.Values)Clear(h);ContinueDebugEvent(pid,tid,Handled);eventPending=false;break;}
    if(kind==2||kind==3) {IntPtr h=OpenThread(0x58,false,tid);if(h==IntPtr.Zero)throw new Exception("OpenThread");threads[tid]=h;if(installed)Arm(h);if(kind==3){IntPtr file=Marshal.ReadIntPtr(e,16);if(file!=IntPtr.Zero)CloseHandle(file);}}
    else if(kind==4) {if(threads.TryGetValue(tid,out var h)){CloseHandle(h);threads.Remove(tid);}}
    else if(kind==5) {Log(new {kind="process-exit",code=Marshal.ReadInt32(e,16)});ContinueDebugEvent(pid,tid,Handled);eventPending=false;attached=false;break;}
    else if(kind==6) {IntPtr file=Marshal.ReadIntPtr(e,16);try {Module((ulong)Marshal.ReadInt64(e,24),file);}finally{if(file!=IntPtr.Zero)CloseHandle(file);}}
    else if(kind==1) {uint code=(uint)Marshal.ReadInt32(e,16);if(code==0x80000004&&Hit(tid))status=Handled;else if(code==0x80000003&&!Ready){Ready=true;Log(new {kind="ready"});}else status=Unhandled;}
    if(!ContinueDebugEvent(pid,tid,status))throw new Exception("ContinueDebugEvent");eventPending=false;
   }
  } catch(Exception ex) {Failure=ex;if(log!=null)Log(new {kind="error",message=ex.ToString()});}
  finally {
   if(eventPending){foreach(var h in threads.Values){try{Clear(h);}catch{}}ContinueDebugEvent(pid,activeTid,Handled);}
   if(attached)DebugActiveProcessStop(pid);foreach(var h in threads.Values)CloseHandle(h);if(process!=IntPtr.Zero){CloseHandle(process);process=IntPtr.Zero;}if(log!=null){Log(new {kind="detached",captures=Captures,saves=Saves});log.Dispose();}Marshal.FreeHGlobal(e);
  }
 }
}
