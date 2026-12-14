// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.IO;
using System.Linq;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Globalization;
using System.Diagnostics;
using System.Windows.Forms;
using System.Runtime.InteropServices;
using System.Threading;

namespace ArcDiagnostics {
internal sealed class Panel : Form {
    [DllImport("user32.dll")] static extern bool RegisterHotKey(IntPtr h,int id,uint mods,uint key);
    [DllImport("user32.dll")] static extern bool UnregisterHotKey(IntPtr h,int id);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h,out uint pid);
    [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h,out BoundsRect rect);
    [StructLayout(LayoutKind.Sequential)] struct BoundsRect { public int left,top,right,bottom; }
    protected override bool ShowWithoutActivation=>true;
    protected override CreateParams CreateParams{
        get{var x=base.CreateParams;x.ExStyle|=0x08000000|0x20|0x80|0x80000;return x;}
    }
    const int W=424,H=425;
    readonly Color ink=Color.FromArgb(238,245,254),dim=Color.FromArgb(160,182,203),
        aqua=Color.FromArgb(72,231,200),blue=Color.FromArgb(114,182,255),gold=Color.FromArgb(255,192,108),
        tile=Color.FromArgb(26,39,55);
    readonly Font body=new Font("Segoe UI",13,GraphicsUnit.Pixel),
        bold=new Font("Segoe UI",14,FontStyle.Bold,GraphicsUnit.Pixel),
        small=new Font("Segoe UI",12,FontStyle.Bold,GraphicsUnit.Pixel),
        large=new Font("Segoe UI",29,FontStyle.Bold,GraphicsUnit.Pixel);
    readonly NotifyIcon tray=new NotifyIcon();
    readonly System.Windows.Forms.Timer timer=new System.Windows.Forms.Timer();
    readonly bool fixture,once;
    readonly string log;
    readonly int pid;
    bool want=true,hot,mark,closing;
    Session session;
    Metrics.View v=new Metrics().Last();
    string state="À espera do Akito X Arc",detail="Inicie o jogo pelo launcher habitual",cost="Só leitura  /  painel externo";
    double retry;
    static string Option(string[] args,string key){int i=Array.IndexOf(args,key);return i<0?null:args[i+1];}
    internal Panel(string[] args,bool preview=false){
        Text="Akito X Arc · Diagnóstico";
        BackColor=Color.FromArgb(14,22,34);
        AutoScaleMode=AutoScaleMode.None;
        FormBorderStyle=FormBorderStyle.None;ShowInTaskbar=false;TopMost=true;
        DoubleBuffered=true;StartPosition=FormStartPosition.Manual;
        Size=new Size(W,H);
        if(preview)return;
        fixture=args.Contains("--fixture");once=args.Contains("--once");
        pid=int.Parse(Option(args,"--pid")??"0");
        log=Option(args,"--log");
        if(log==null&&!fixture&&!args.Contains("--no-log")){
            var candidate=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),"app.akitox.arc","logs","launcher.log");
            if(File.Exists(candidate))log=candidate;
        }
        if(log!=null){log=Path.GetFullPath(log);if(!log.EndsWith(".log",StringComparison.OrdinalIgnoreCase))throw new ArgumentException("Use um log");}
        want=(args.Contains("--show")||fixture)&&!args.Contains("--hidden");
        Directory.CreateDirectory(Session.Root);
        Opacity=.95;
        hot=RegisterHotKey(Handle,10,0x4006,(uint)Keys.F10);
        mark=RegisterHotKey(Handle,11,0x4006,(uint)Keys.F11);
        var menu=new ContextMenuStrip();
        menu.Items.Add("Mostrar ou ocultar painel",null,(s,e)=>Toggle());
        menu.Items.Add("Marcar ocorrência",null,(s,e)=>Bookmark());
        menu.Items.Add("Abrir sessões",null,(s,e)=>Process.Start("explorer.exe","\""+(session?.Dir??Session.Root)+"\""));
        menu.Items.Add("Sair do diagnóstico",null,(s,e)=>Close());
        tray.ContextMenuStrip=menu;tray.Icon=SystemIcons.Information;tray.Text="Arc · Ctrl+Shift+F10 painel / F11 com Ctrl+Shift marca";tray.Visible=true;
        tray.DoubleClick+=(s,e)=>Toggle();
        if(!hot||!mark)tray.ShowBalloonTip(4000,Text,"Atalho ocupado. Use o menu do ícone na bandeja.",ToolTipIcon.Warning);
        Locate();timer.Interval=500;timer.Tick+=(s,e)=>Pulse();timer.Start();
    }
    void Locate(){
        var bounds=Screen.PrimaryScreen.WorkingArea;
        if(session!=null){
            var h=session.Target.MainWindowHandle;
            if(h!=IntPtr.Zero && GetWindowRect(h,out var r)&&r.right-r.left>200){
                var screen=Screen.FromHandle(h).Bounds;
                var win=Rectangle.Intersect(screen,Rectangle.FromLTRB(r.left,r.top,r.right,r.bottom));
                if(win.Width>220 && win.Height>220)bounds=win;
            }
        }
        double scale=Math.Min(1,Math.Min((bounds.Width-28.0)/W,(bounds.Height-28.0)/H));
        Size=new Size((int)(W*scale),(int)(H*scale));
        Location=new Point(bounds.Right-Width-14,bounds.Top+14);
    }
    void Bookmark(){session?.Mark();detail=session?.LastEvent??"Nenhuma sessão ativa";Invalidate();}
    void Toggle(){
        want=!want;
        if(want){Locate();Show();}else Hide();
        session?.Note("painel",want?"Visível":"Oculto");
    }
    protected override void WndProc(ref Message m){
        if(m.Msg==0x312){if((int)m.WParam==10)Toggle();if((int)m.WParam==11)Bookmark();return;}
        if(m.Msg==0x84){m.Result=(IntPtr)(-1);return;}
        base.WndProc(ref m);
    }
    void End(){
        var old=session;session=null;
        if(old==null)return;
        try{old.Dispose();detail=old.LastEvent;}catch(Exception e){detail="Erro ao fechar · "+e.Message;}
        state="Sessão encerrada";v=new Metrics().Last();cost="Dados salvos · menu na bandeja";
        if(once&&!closing)Close();
    }
    void Pulse(){
        if(closing)return;
        try{
            if(session!=null&&session.Target.HasExited){End();if(once)return;}
            if(session==null&&Metrics.Now>=retry){
                retry=Metrics.Now+1500;
                var all=Process.GetProcessesByName(fixture?"ArcPresentFixture":"AkitoXArcCore");
                var targets=all.Where(p=>pid==0||p.Id==pid).ToArray();
                foreach(var p in all)if(targets.Length!=1||p.Id!=targets[0].Id)p.Dispose();
                if(targets.Length>1)state="Vários núcleos · selecione o PID";
                else if(targets.Length==1){
                    session=new Session(targets[0],log,fixture);
                    state="Iniciando sensores";detail="Sessão "+session.Data.Pid;
                }
            }
            if(session!=null){
                session.Tail();
                GetWindowThreadProcessId(GetForegroundWindow(),out uint fg);
                bool front=fg==session.Data.Pid;
                lock(session.Gate)v=session.Data.Snapshot(Metrics.Now,Session.Utc);
                session.Sample(v,Visible,front);
                state=(front?"Em foco":"Sem foco")+"   /   "+(session.Notice=="Monitorando"?v.Info:session.Notice);
                detail=session.LastEvent;
                cost="Ferramentas   "+Metrics.F(session.CpuCost,"0.00")+"% CPU   ·   "+Metrics.F(session.MemoryCost,"0")+" MiB   ·   "+(log==null?"sem log":"log ativo");
                if(Visible)Locate();
            }
        }catch(Exception e){
            End();retry=Metrics.Now+15000;state="Coleta interrompida";detail=e.Message;
            try{File.AppendAllText(Path.Combine(Session.Root,"falhas.txt"),DateTime.UtcNow.ToString("O")+" "+e.Message+Environment.NewLine);}catch(IOException){}
        }
            if(Visible)Invalidate();
    }
    protected override void OnFormClosing(FormClosingEventArgs e){
        closing=true;timer.Stop();End();
        if(hot)UnregisterHotKey(Handle,10);if(mark)UnregisterHotKey(Handle,11);
        tray.Visible=false;
        base.OnFormClosing(e);
    }
    protected override void Dispose(bool disposing){
        if(disposing){timer.Dispose();tray.Dispose();body.Dispose();bold.Dispose();small.Dispose();large.Dispose();}
        base.Dispose(disposing);
    }
    void Draw(Graphics g){
        g.Clear(BackColor);g.TextRenderingHint=System.Drawing.Text.TextRenderingHint.AntiAliasGridFit;
        g.SmoothingMode=SmoothingMode.AntiAlias;
        void box(Color c,int x,int y,int w,int h){using(var b=new SolidBrush(c))g.FillRectangle(b,x,y,w,h);}
        void text(string s,int x,int y,Font font,Color c,int w=0){
            using(var b=new SolidBrush(c))using(var f=new StringFormat{Trimming=StringTrimming.EllipsisCharacter,FormatFlags=StringFormatFlags.NoWrap})
                g.DrawString(s,font,b,new RectangleF(x,y,w==0?W-x-10:w,45),f);
        }
        string fmt(double x)=>Metrics.F(x);
        box(aqua,0,0,W,3);
        text("AKITO X ARC",14,12,bold,ink);text("/   DIAGNÓSTICO",112,14,small,aqua);
        text("DX12    •    B580",315,14,small,dim);
        text(state,14,37,body,dim);
        text(fmt(v.Fps),13,54,large,ink,104);text("FPS WINDOWS",15,92,small,dim);
        text(fmt(v.Low),127,63,bold,ink);text("1% LOW",127,92,small,dim);
        text(fmt(v.P95),220,63,bold,ink);text("P95  ms",220,92,small,dim);
        text(fmt(v.P99),314,63,bold,ink);text("P99  ms",314,92,small,dim);
        box(tile,16,118,392,66);
        float cap=80;
        float y(double ms)=>182-(float)Math.Min(ms,cap)*62/cap;
        using(var p=new Pen(Color.FromArgb(150,gold),1){DashStyle=DashStyle.Dash})g.DrawLine(p,16,y(1000.0/30),408,y(1000.0/30));
        if(v.Plot.Length>1){
            var pts=v.Plot.Select((a,i)=>new PointF(17+390f*i/(v.Plot.Length-1),y(a))).ToArray();
            using(var p=new Pen(aqua,1.4f))g.DrawLines(p,pts);
        }
        text("P50  "+fmt(v.P50)+" ms      GPU ativa  "+fmt(v.Busy)+" ms",14,189,body,dim);
        text("33,3 ms",350,189,small,gold);
        void row(int pos,string label,string left,string right){
            text(label,14,pos,small,blue);text(left,94,pos-1,body,ink,143);text(right,240,pos-1,body,ink,174);
        }
        row(216,"NÚCLEO","CPU   "+fmt(v.Cpu)+"%","Motor GPU   "+fmt(v.Gpu)+"%");
        row(239,"MEMÓRIA","RAM   "+fmt(v.Ram)+" GiB","VRAM   "+fmt(v.Vram)+" GiB");
        row(262,"COMMIT",fmt(v.Private)+" GiB privados",fmt(v.Headroom)+" GiB livres no PC");
        row(285,"PLACA",fmt(v.Temp)+" °C   /   "+fmt(v.Power)+" W",v.Dropped+" descartes   ·   "+v.N+" exib.");
        box(tile,14,312,396,49);
        text(v.Tip,20,315,small,v.Alert?gold:aqua,385);
        text(detail,20,336,body,ink,385);
        text(cost,14,367,body,dim);
        text((hot?"Ctrl+Shift+F10  Painel":"Painel na bandeja")+"      "+(mark?"Ctrl+Shift+F11  Marcar":"Marcar na bandeja"),14,396,small,blue);
    }
    protected override void OnPaint(PaintEventArgs e){
        e.Graphics.ScaleTransform(Width/(float)W,Height/(float)H);Draw(e.Graphics);
    }
    static void Render(string[] args){
        var data=new Metrics();
        var cut=long.Parse(args[4]);long limit=0;
        foreach(var line in File.ReadLines(args[1])){
            if(line.StartsWith("# begin,")){
                var f=line.Split(',');
                limit=(long.Parse(f[1])+long.Parse(f[2]))/2+(long)((cut-long.Parse(f[3])/10000.0)*long.Parse(f[4])/1000.0);
            }else if(char.IsDigit(line[0])&&long.Parse(line.Split(',')[1])>limit)break;
            data.Frame(line);
        }
        foreach(var line in File.ReadLines(args[2])){
            if(char.IsDigit(line[0])&&long.Parse(line.Split(',')[0])>cut)break;
            data.Sensor(line);
        }
        using(var p=new Panel(args,true))using(var bm=new Bitmap(W,H))using(var g=Graphics.FromImage(bm)){
            p.v=data.Snapshot(limit*1000.0/Stopwatch.Frequency,cut);p.hot=p.mark=true;
            if(p.v.N<100||double.IsNaN(p.v.Cpu))throw new Exception("Cobertura insuficiente");
            p.state="Reprodução de registro   /   PID "+data.Pid;
            p.detail="Janela móvel de 10 s   ·   "+p.v.Errors+" descontinuidades";
            p.cost="Arquivo histórico   ·   não certifica a meta";
            p.Draw(g);
            using(var f=new FileStream(args[3],FileMode.CreateNew,FileAccess.Write))bm.Save(f,System.Drawing.Imaging.ImageFormat.Png);
        }
    }
    [STAThread] static int Main(string[] args){
        try{
            CultureInfo.CurrentCulture=Metrics.Pt;
            SetProcessDpiAwarenessContext((IntPtr)(-4));
            Application.EnableVisualStyles();
            if(args.Contains("--test")){Metrics.Check();return 0;}
            if(args.Contains("--render")){Render(args);return 0;}
            if(args.Contains("--summary")){Report.Save(args[1],Option(args,"--dred"));return 0;}
            using(var mutex=new Mutex(true,@"Local\AkitoXArcDiagnostics",out bool first)){
                if(!first)return 2;
                using(var form=new Panel(args))
                using(var ctx=new ApplicationContext()){
                    form.FormClosed+=(s,e)=>ctx.ExitThread();
                    if(form.want)form.Show();
                    form.Pulse();
                    if(!form.IsDisposed)Application.Run(ctx);
                }
            }
            return 0;
        }catch(Exception e){
            Directory.CreateDirectory(Session.Root);
            File.AppendAllText(Path.Combine(Session.Root,"falhas.txt"),DateTime.UtcNow.ToString("O")+" "+e+Environment.NewLine);
            return 1;
        }
    }
}
}
