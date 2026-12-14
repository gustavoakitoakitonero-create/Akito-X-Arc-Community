// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Linq;
using System.Collections.Generic;
using System.Globalization;
using System.Diagnostics;

namespace ArcDiagnostics {
internal sealed class Metrics {
    internal const double GiB=1073741824.0;
    internal static readonly CultureInfo Pt=CultureInfo.GetCultureInfo("pt-BR");
    internal static double D(string value){
        double v;
        return double.TryParse(value,NumberStyles.Float,CultureInfo.InvariantCulture,out v) &&
            !double.IsInfinity(v) && v>=0 ? v : double.NaN;
    }
    internal static string F(double n,string fmt="0.0") => double.IsNaN(n)?"—":n.ToString(fmt,Pt);
    internal static string Csv(double n) => double.IsNaN(n)?"":n.ToString("0.####",CultureInfo.InvariantCulture);
    internal static double Now => Stopwatch.GetTimestamp()*1000.0/Stopwatch.Frequency;
    sealed class Point {
        internal double At,Dur,Busy;
    }
    readonly Queue<Point> shown=new Queue<Point>();
    readonly Queue<double> drops=new Queue<double>();
    string chain;
    long previous,frequency;
    double lastAt, duration;
    internal int Gaps,Invalid,Events,Pid;
    internal long MachineTime;
    internal string Status="Aguardando eventos";
    internal void Reset(string reason){
        shown.Clear();drops.Clear();previous=0;chain=null;lastAt=0;duration=0;Status=reason;
    }
    internal void Frame(string line){
        var s=line.Split(',');
        if(s[0]=="# pid"){
            int v=int.Parse(s[1]); if(Pid!=0&&v!=Pid)throw new FormatException("PID divergente");
            Pid=v;return;
        }
        if(s[0]=="# begin"){
            Reset("Aquecendo");
            frequency=long.Parse(s[4]);
            if(frequency<=0 || long.Parse(s[2])<long.Parse(s[1]) ||
               (long.Parse(s[2])-long.Parse(s[1]))*1000.0>frequency)throw new FormatException("Âncora QPC");
            return;
        }
        if(s[0]=="chain"||s[0]=="# end")return;
        if(frequency<=0||s.Length!=8||!ulong.TryParse(s[0],out ulong c)||c==0||
           !long.TryParse(s[1],out long q)||q<=0||!(s[7]=="0"||s[7]=="1")||
           !(s[2]=="0"||s[2]=="1"||s[2]=="2")){
            Invalid++;Reset("Evento ou tipo não aceito");return;
        }
        double dt=D(s[6]),dur=D(s[3]),lat=D(s[4]),busy=D(s[5]);
        if(chain!=null && chain!=s[0]){Gaps++;Reset("Troca de superfície");}
        if(previous!=0 && (previous>=q || double.IsNaN(dt)||Math.Abs((q-previous)*1000.0/frequency-dt)>=.1)){
            Gaps++;Reset("Lacuna na série");
        }
        chain=s[0];previous=q;Events++;
        var start=q*1000.0/frequency;
        if(s[7]=="1"){drops.Enqueue(start);Trim(start);return;}
        if(!(dur>0)||double.IsNaN(lat)){Invalid++;Reset("Exibição indisponível");return;}
        double at=start+lat;
        if(lastAt!=0 && (at<=lastAt || Math.Abs(at-lastAt-duration)>=.25)){
            Gaps++;Reset("Descontinuidade de exibição");chain=s[0];previous=q;
        }
        lastAt=at;duration=dur;
        shown.Enqueue(new Point { At=at,Dur=dur,Busy=busy });
        Trim(at);
        Status=shown.Count<3?"Aquecendo":"Eventos do Windows";
    }
    void Trim(double t){
        while(shown.Count>0 && (shown.Peek().At<t-10000||shown.Count>8192))shown.Dequeue();
        while(drops.Count>0 && (drops.Peek()<t-10000||drops.Count>8192))drops.Dequeue();
    }
    string[] header;
    Dictionary<string,double> sensors=new Dictionary<string,double>();
    internal void Sensor(string line){
        var fields=line.Split(',');
        if(fields[0]=="utc_ms"){header=fields;return;}
        if(header==null||fields.Length!=header.Length||!long.TryParse(fields[0],out long stamp)||
          !int.TryParse(fields[2],out int pid)||pid!=Pid||stamp<=MachineTime)
            throw new FormatException("Amostra de hardware inconsistente");
        var row=new Dictionary<string,double>();
        for(int i=0;i<header.Length;i++)row.Add(header[i],D(fields[i]));
        if(!row.ContainsKey("private_commit_bytes")||!row.ContainsKey("system_commit_headroom_bytes"))
            throw new FormatException("Sensor incompleto");
        MachineTime=stamp;sensors=row;
    }
    internal double Get(string name)=>sensors.TryGetValue(name,out double v)?v:double.NaN;
    internal sealed class View {
        internal double Fps=double.NaN,Low=double.NaN,P50=double.NaN,P95=double.NaN,P99=double.NaN,
            Busy=double.NaN,Mean=double.NaN,Headroom,Private,Ram,Cpu,Gpu,Vram,Power,Temp,Free,Pages;
        internal int N,Dropped,Errors;
        internal double[] Plot=new double[0];
        internal string Info,Tip;
        internal bool Alert;
        internal string Advice(){
            if(Headroom<4 || Free<3 || Private>=25){Alert=true;return "Memória sob pressão · reduzir retenção opcional";}
            if(Vram>=10){Alert=true;return "VRAM alta · revisar texturas e residência";}
            if(N<3)return "Sem estimativa de desempenho neste intervalo";
            if(P95>45 && P95>P50*1.7)return "Picos de tempo · cruzar esperas, I/O e pipelines";
            if(Gpu>=90 && Busy>=.8*Mean)return "GPU ocupada · comparar escala interna e RT";
            if(Cpu>=75 && Gpu<80)return "CPU ocupada · revisar preparação e submissões";
            if(Pages>250 && Free<5)return "Paginação alta · verificar pressão e leituras";
            if(Dropped>0)return "Descartes · revisar ritmo de apresentação";
            return "Sem causa isolada · compare a mesma cena";
        }
    }
    internal View Snapshot(double qpc,long utc){
        bool fresh=MachineTime>0 && utc>=MachineTime-100 && utc-MachineTime<2600;
        double metric(string key)=>fresh?Get(key):double.NaN;
        var v=new View {Info=Status,Errors=Gaps+Invalid,Headroom=metric("system_commit_headroom_bytes")/GiB,
          Cpu=metric("cpu_process_pct"),Gpu=metric("process_busiest_engine_pct"),
          Vram=metric("process_dedicated_bytes")/GiB,Ram=metric("working_set_bytes")/GiB,
          Private=metric("private_commit_bytes")/GiB, Free=metric("ram_available_bytes")/GiB,
          Power=metric("igcl_gpu_chip_watts"),Temp=metric("gpu_temp_c"),Pages=metric("pages_in_s")};
        if(lastAt>0 && (qpc-lastAt>1800 || qpc-lastAt < -100))v.Info="Sem evento recente";
        else if(shown.Count>=3){
            v.N=shown.Count;v.Dropped=drops.Count;
            v.Plot=shown.Select(x=>x.Dur).ToArray();
            var t=v.Plot.OrderBy(x=>x).ToArray();
            double p(double q)=>t[(int)Math.Ceiling(t.Length*q)-1];
            v.Mean=t.Average();v.Fps=1000/v.Mean;
            v.P50=p(.5);v.P95=p(.95);v.P99=p(.99);
            if(t.Length>=100)v.Low=1000/t.Skip(t.Length-(int)Math.Ceiling(.01*t.Length)).Average();
            if(shown.All(x=>!double.IsNaN(x.Busy)))v.Busy=shown.Average(x=>x.Busy);
        }
        v.Tip=v.Advice();
        return v;
    }
    internal View Last()=>Snapshot(lastAt,MachineTime);
    internal static void Check(){
        void ok(bool v){if(!v)throw new Exception("Regressão de métricas");}
        var m=new Metrics();
        m.Frame("# pid,77");m.Frame("# begin,0,0,1,1000");
        for(int i=1;i<=500;i++)m.Frame("1,"+(20*i)+",0,20,3,12,20,0");
        var a=m.Last();ok(a.N==500&&a.Fps==50&&a.Low==50&&a.P99==20&&a.Busy==12);
        m.Frame("1,10020,0,0,0,0,20,1");ok(m.Last().Dropped==1);
        m.Frame("1,10040,0,20,3,12,20,0");ok(m.Gaps==1&&double.IsNaN(m.Last().Fps));
        m.Frame("2,10060,0,20,3,12,20,0");ok(m.Gaps==2);
        m.Frame("2,10080,4,20,3,12,20,0");ok(m.Invalid==1);
        m.Sensor("utc_ms,elapsed_ms,pid,private_commit_bytes,system_commit_headroom_bytes,cpu_process_pct");
        m.Sensor("10000,11,77,900,1234,34.1");
        ok(m.Last().Alert && m.Last().Cpu==34.1 && double.IsNaN(m.Snapshot(0,13000).Cpu));
        try{m.Sensor("11000,22,78,500,12,89");throw new Exception("PID");}catch(FormatException){}
    }
}
}
