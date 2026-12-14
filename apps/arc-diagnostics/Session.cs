// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.IO;
using System.Diagnostics;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using System.Collections.Generic;

namespace ArcDiagnostics {
internal sealed class Session:IDisposable {
    internal static string Root=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"AkitoX-Arc-Diagnostics");
    internal static string Bin=AppDomain.CurrentDomain.BaseDirectory;
    internal static string Hash(string path){
        using(var s=File.OpenRead(path))using(var a=SHA256.Create())return BitConverter.ToString(a.ComputeHash(s)).Replace("-","");
    }
    internal readonly string Dir;
    internal readonly Process Target;
    internal readonly Metrics Data=new Metrics();
    internal readonly object Gate=new object();
    internal string Notice="Monitorando",LastEvent="Sem ocorrências registradas";
    internal int Marks;
    internal readonly string Log;
    internal readonly bool Fixture;
    long offset;
    readonly List<Process> children=new List<Process>();
    readonly List<StreamWriter> files=new List<StreamWriter>();
    readonly StreamWriter events,stats;
    bool closed;
    int segment;
    double nextWrite;
    Process pm;
    internal static long Utc=>DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
    static readonly Regex interesting=new Regex(@"(DEVICE_HUNG|DEVICE_REMOVED|DEVICE_RESET|0x887A000[567]|out of memory|invalid capture discarded|pipelines: every queued one is made|waiting on pipeline|frame interval exceeded threshold)",RegexOptions.IgnoreCase|RegexOptions.CultureInvariant);
    static readonly Regex value=new Regex(@"\b(dt_ms|gpu_wait_ms|thin_wait_ms|pso_wait_ms|making|draws|made)=([0-9.]+)");
    static readonly Regex rgb=new Regex(@"Arc RGB rows stage=""(scene|input|output)"" clock=(\d+) pair=(\d+) width=(\d+).*?bad=(\d+) black=(\d+) green=(\d+) short=(\d+)");
    readonly Dictionary<string,Queue<int[]>> colors=new Dictionary<string,Queue<int[]>>();
    internal Session(Process target,string log,bool fixture){
        Target=target;Data.Pid=target.Id;Log=log;Fixture=fixture;
        Dir=Path.Combine(Root,DateTime.UtcNow.ToString("yyyyMMdd-HHmmss-fff")+"-"+target.Id);
        Directory.CreateDirectory(Dir);
        try{
            if(log!=null&&File.Exists(log))offset=new FileInfo(log).Length;
            events=Writer("eventos.tsv");events.WriteLine("utc_ms\tclasse\tdetalhe");
            stats=Writer("amostras.csv");
            stats.WriteLine("utc_ms,pid,n,fps_windows,low1,p50_ms,p95_ms,p99_ms,gpu_busy_ms,dropped,breaks,cpu_pct,gpu_engine_pct,ram_gib,private_gib,commit_free_gib,vram_gib,gpu_chip_w,visible,tools_cpu_pct,tools_ws_mib,foreground");
            File.WriteAllText(Path.Combine(Dir,"origem.txt"),"UTC "+DateTime.UtcNow.ToString("O")+"\r\nPID "+Data.Pid+
              "\r\nCore SHA256 "+Hash(target.MainModule.FileName)+"\r\nPainel SHA256 "+Hash(Process.GetCurrentProcess().MainModule.FileName)+
              "\r\n"+(fixture?"Teste controlado":"Diagnóstico externo")+"\r\n",Encoding.UTF8);
            StartPM();
            Start("ArcTelemetryIntel-Offload.exe",Data.Pid+" 7200"+(fixture?" --fixture":""),"sensores.csv",false);
        }catch{Dispose();throw;}
    }
    StreamWriter Writer(string name){
        var w=new StreamWriter(new FileStream(Path.Combine(Dir,name),FileMode.CreateNew,FileAccess.Write,FileShare.Read),new UTF8Encoding(false));
        files.Add(w);return w;
    }
    internal void Note(string kind,string text){
        lock(Gate){
            if(closed)return;
            LastEvent=text;events.WriteLine(Utc+"\t"+kind+"\t"+text);events.Flush();
        }
    }
    void StartPM(){
        segment++;
        pm=Start("ArcDisplay.exe",Data.Pid+" 480 -","quadros-"+segment.ToString("D3")+".csv",true);
    }
    Process Start(string file,string args,string name,bool display){
        var tool=Path.Combine(Bin,file);
        if(Hash(tool)!=(display?Pins.Display:Pins.Telemetry))throw new IOException("Coletor divergente: "+file);
        var output=Writer(name);
        var p=new Process{StartInfo=new ProcessStartInfo(tool,args){UseShellExecute=false,RedirectStandardOutput=true,
            RedirectStandardError=true,CreateNoWindow=true,WorkingDirectory=Bin}};
        p.OutputDataReceived+=(o,a)=>{
            if(a.Data==null)return;
            lock(Gate){
                if(closed)return;
                try{output.WriteLine(a.Data);if(display)Data.Frame(a.Data);else Data.Sensor(a.Data);}
                catch(Exception e){Notice="Leitura inválida · "+e.GetType().Name; if(display)Data.Reset("Série rejeitada");}
            }
        };
        p.ErrorDataReceived+=(o,a)=>{
            if(a.Data==null||a.Data.StartsWith("PM API")||a.Data.StartsWith("metric="))return;
            lock(Gate){
                if(closed)return;
                try{events.WriteLine(Utc+"\t"+file+"\t"+a.Data.Replace('\t',' '));}catch(IOException){Notice="Erro de gravação";}
            }
        };
        p.Start();children.Add(p);p.BeginOutputReadLine();p.BeginErrorReadLine();return p;
    }
    void Parse(string line){
        var m=interesting.Match(line);
        if(m.Success){
            var fields=value.Matches(line).Cast<Match>().ToArray();
            if(m.Value.StartsWith("frame interval")){
                if(!fields.Any(x=>x.Groups[1].Value=="dt_ms"&&Metrics.D(x.Groups[2].Value)>=80))return;
                Note("pico","Pico · "+string.Join(" ",fields.Select(x=>x.Value)));
            }else if(m.Value.StartsWith("pipelines:"))Note("pso","Fila inicial preparada · "+string.Join(" ",fields.Select(x=>x.Value)));
            else if(m.Value.StartsWith("invalid"))Note("foco","Benchmark descartado pelo núcleo");
            else Note("núcleo",m.Value);
            return;
        }
        if(!line.Contains("Arc RGB rows"))return;
        var r=rgb.Match(line);if(!r.Success)return;
        var k=r.Groups[1].Value;
        var v=Enumerable.Range(2,7).Select(i=>int.Parse(r.Groups[i].Value)).ToArray();
        if(v[3]>0)Note("cor","Valor não finito · "+k+" #"+v[0]);
        if(!colors.TryGetValue(k,out var q))colors[k]=q=new Queue<int[]>();
        q.Enqueue(v);if(q.Count<3)return;
        int[] a=q.Dequeue(),b=q.Peek(),c=v;
        int id=k=="scene"?0:1;
        if(a[id]+1!=b[id]||b[id]+1!=c[id]||a[2]!=b[2]||b[2]!=c[2])return;
        if(b[5]-Math.Max(a[5],c[5])>=Math.Max(6,b[2]*.02))
            Note("cor","Possível pulso verde · "+k+" #"+b[0]);
        if(b[4]-Math.Max(a[4],c[4])>=b[2]*.6)
            Note("cor","Possível escurecimento · "+k+" #"+b[0]);
    }
    internal void Tail(){
        if(Log==null||!File.Exists(Log))return;
        try{
            using(var f=new FileStream(Log,FileMode.Open,FileAccess.Read,FileShare.ReadWrite|FileShare.Delete)){
                if(f.Length<offset){offset=0;colors.Clear();}
                if(f.Length-offset>1048576){offset=f.Length;colors.Clear();Note("log","Leitura parcial · excesso de dados");return;}
                if(f.Length<=offset)return;
                f.Position=offset;
                byte[] buf=new byte[f.Length-offset];
                int n=f.Read(buf,0,buf.Length),end=Array.LastIndexOf(buf,(byte)10,n-1,n);
                if(end<0)return;
                offset+=end+1;
                foreach(var line in Encoding.UTF8.GetString(buf,0,end).Split('\n'))Parse(line);
            }
        }catch(IOException){Notice="Log ocupado";}catch(UnauthorizedAccessException){Notice="Sem leitura do log";}
    }
    readonly Process self=Process.GetCurrentProcess();
    readonly Dictionary<int,double> history=new Dictionary<int,double>();
    double sampleTime;
    internal double CpuCost=double.NaN,MemoryCost;
    internal void Sample(Metrics.View v,bool visible,bool foreground){
        double t=Metrics.Now;
        if(t<nextWrite)return;
        nextWrite=t+1000;
        if(pm.HasExited && !Target.HasExited){
            if(pm.ExitCode==0&&segment<15){pm.WaitForExit();StartPM();}
            else Notice="PresentMon parou · ver eventos";
        }
        if(children[1].HasExited && !Target.HasExited)Notice="Sensores parados · ver eventos";
        double cpu=0,ram=0;
        foreach(var proc in children.Concat(new[]{self})){
            try{
                if(proc.HasExited)continue;
                proc.Refresh();double u=proc.TotalProcessorTime.TotalMilliseconds;
                if(history.TryGetValue(proc.Id,out double prev))cpu+=Math.Max(0,u-prev);
                history[proc.Id]=u;ram+=proc.WorkingSet64;
            }catch(InvalidOperationException){}
        }
        if(sampleTime>0)CpuCost=100*cpu/(t-sampleTime)/Environment.ProcessorCount;
        sampleTime=t;MemoryCost=ram/1048576;
        lock(Gate){
            stats.WriteLine(string.Join(",",new double[]{Utc,Data.Pid,v.N,v.Fps,v.Low,v.P50,v.P95,v.P99,v.Busy,v.Dropped,v.Errors,
              v.Cpu,v.Gpu,v.Ram,v.Private,v.Headroom,v.Vram,v.Power,visible?1:0,CpuCost,MemoryCost,foreground?1:0}.Select(Metrics.Csv)));
            foreach(var w in files)w.Flush();
        }
    }
    internal void Mark(){Note("marca","Marca "+(++Marks)+" · "+DateTime.Now.ToString("HH:mm:ss.fff"));}
    internal void Stop(){
        foreach(var child in children){
            try{
                if(!child.WaitForExit(Target.HasExited?1600:100)){
                    child.Kill();
                    if(!child.WaitForExit(1000))continue;
                }
                // Drains redirected lines after the process has actually exited.
                child.WaitForExit();
            }catch(InvalidOperationException){}
        }
        Tail();
    }
    public void Dispose(){
        try{Stop();}finally{
            lock(Gate){closed=true;foreach(var w in files)w.Dispose();}
            foreach(var p in children)p.Dispose();self.Dispose();Target.Dispose();
            if(stats!=null){
                string removal=null;
                try{
                    if(!Fixture && Log!=null){
                        var folder=Path.GetDirectoryName(Log);
                        if(Path.GetFileName(Log).Equals("launcher.log",StringComparison.OrdinalIgnoreCase))
                            folder=Path.GetDirectoryName(folder);
                        folder=Path.Combine(folder,"data");
                        if(Directory.Exists(folder)){
                            var created=Directory.GetCreationTimeUtc(Dir);
                            var files=Directory.GetFiles(folder,"arc-removal-"+Data.Pid+"-*.log")
                                .Where(x=>File.GetLastWriteTimeUtc(x)>=created.AddSeconds(-3)).ToArray();
                            if(files.Length==1)removal=files[0];
                        }
                    }
                    Report.Save(Dir,removal);
                }catch(FormatException){Report.Save(Dir);}
            }
        }
    }
}
}
