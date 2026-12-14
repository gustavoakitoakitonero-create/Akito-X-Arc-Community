// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Linq;
using System.IO;
using System.Globalization;
using System.Collections.Generic;
using System.Text;
using System.Text.RegularExpressions;
namespace ArcDiagnostics {
internal static class Report {
    static string F(double n)=>Metrics.F(n,"0.00");
    internal static string Summarize(string dir,string removal){
        var rowsIn=File.ReadAllLines(Path.Combine(dir,"amostras.csv"));
        var header=rowsIn.First().Split(',');
        var fields="utc_ms,pid,n,fps_windows,p50_ms,p95_ms,p99_ms,gpu_busy_ms,dropped,breaks,cpu_pct,gpu_engine_pct,ram_gib,private_gib,commit_free_gib,vram_gib,gpu_chip_w,visible,tools_cpu_pct,tools_ws_mib,foreground".Split(',');
        int[] order=fields.Select(x=>Array.IndexOf(header,x)).ToArray();
        if(order.Any(x=>x<0)||header.Distinct().Count()!=header.Length)throw new InvalidDataException("Cabeçalho incompatível");
        var data=rowsIn.Skip(1).Select(line=>{
            var parts=line.Split(',');
            if(parts.Length!=header.Length)throw new InvalidDataException("Linha incompleta");
            return order.Select(i=>Metrics.D(parts[i])).ToArray();
        }).ToArray();
        var b=new StringBuilder();
        void line(string s=""){b.AppendLine(s);}
        line("# Akito X Arc · Diagnóstico DX12");line();
        line("Sessão local "+Path.GetFileName(dir)+" · "+data.Length+" amostras de diagnóstico.");
        line("O painel usa janelas móveis de até 10 s. Elas se sobrepõem. Este resumo inclui menus e carregamentos e não certifica gameplay, FPS sustentado ou leitura física do monitor.");
        if(data.Length==0)return b.ToString();
        if(data.Any(a=>a[1]!=data[0][1]))throw new FormatException("Mais de um PID");
        if(removal!=null){
            var log=File.ReadAllLines(removal);
            if(!log.Any(x=>x.StartsWith("armed pid="+(int)data[0][1]+" ")))throw new FormatException("PID do incidente divergente");
            var result=log.Select(x=>Regex.Match(x,@"^removed unix_ms=(\d+) frame=(\d+) fence=\d+ reason=(0x[\dA-Fa-f]{8})")).FirstOrDefault(x=>x.Success);
            if(result!=null){
                long ms=long.Parse(result.Groups[1].Value);
                if(ms<data[0][0]-3000||ms>data.Last()[0]+10000)throw new FormatException("Outra sessão");
                line();line("## Interrupção da GPU");line();
                line("Quadro "+result.Groups[2].Value+" · motivo "+result.Groups[3].Value+" · "+DateTimeOffset.FromUnixTimeMilliseconds(ms).UtcDateTime.ToString("O")+".");
                foreach(string text in log){
                    var a=Regex.Match(text,@"^page_va=(0x[0-9A-Fa-f]+) existing=(true|false) freed=(true|false)");
                    if(a.Success)line("- Endereço DRED "+a.Groups[1].Value+" · correspondência ativa "+a.Groups[2].Value+" · liberada "+a.Groups[3].Value+".");
                    var p=Regex.Match(text,@"^partial node=(\d+) done=(\d+) count=(\d+) next_unconfirmed=Some\((\d+)\)");
                    if(p.Success)line("- Nó "+p.Groups[1].Value+" · progresso "+p.Groups[2].Value+"/"+p.Groups[3].Value+" · próxima operação sem confirmação "+p.Groups[4].Value+".");
                    var t=Regex.Match(text,@"candidate_list=(\d+).*?queue=(\w+).*?next unconfirmed op \d+ \[([a-zA-Z ]+)\[([a-zA-Z0-9, ]+)\]");
                    if(t.Success)line("- Lista candidata "+t.Groups[1].Value+" · fila "+t.Groups[2].Value+" · "+t.Groups[3].Value+t.Groups[4].Value+".");
                }
                var last=data.LastOrDefault(a=>a[0]<=ms&&ms-a[0]<=2000);
                if(last!=null)line("- Última coleta "+(ms-(long)last[0])+" ms antes do alerta · commit livre "+F(last[14])+" GiB · VRAM do processo "+F(last[15])+" GiB.");
                line("A posição da lista registra progresso. A causa da falha e a propriedade do endereço exigem validação adicional.");
            }
        }
        double mean(IEnumerable<double[]> rows,int k)=>rows.Select(a=>a[k]).Where(v=>!double.IsNaN(v)).DefaultIfEmpty(double.NaN).Average();
        double extreme(int k,bool min=false){
            var x=data.Select(a=>a[k]).Where(v=>!double.IsNaN(v)).DefaultIfEmpty(double.NaN);
            return min?x.Min():x.Max();
        }
        var usable=data.Where(a=>a[20]==1&&a[2]>=100).ToArray();
        line();
        line("## Carga observada");line();
        line("Em foco e com pelo menos 100 eventos na janela, "+usable.Length+" amostras. CPU média do processo "+F(mean(usable,10))+"%. Motor mais ocupado da GPU no processo "+F(mean(usable,11))+"% em média.");
        line();
        line("Picos do processo em GiB · RAM residente "+F(extreme(12))+" · commit privado "+F(extreme(13))+" · memória dedicada "+F(extreme(15))+". Menor folga de commit do Windows "+F(extreme(14,true))+" GiB.");
        line("Descontinuidades ou eventos inválidos acumulados pelo leitor de quadros · "+Metrics.F(extreme(9),"0")+".");
        line();
        line("## Custo do painel e dos coletores");line();
        line("|Painel|Amostras|CPU média do PC (%)|Soma média residente (MiB)|");
        line("|---|---:|---:|---:|");
        foreach(int flag in new[]{1,0}){
            var a=data.Where(x=>x[17]==flag&&!double.IsNaN(x[18])).ToArray();
            line("|"+(flag==1?"Visível":"Oculto")+"|"+a.Length+"|"+F(mean(a,18))+"|"+F(mean(a,19))+"|");
        }
        line();
        line("A soma pode contar páginas compartilhadas mais de uma vez. O custo não inclui o serviço do Windows, a composição do desktop ou a instrumentação interna do jogo. Painel oculto continua coletando. Para medir impacto no FPS, repetir o mesmo trecho com e sem o aplicativo.");
        line();line("## O que testar primeiro");line();
        if(extreme(14,true)<4 || extreme(13)>=25)line("- Pouca folga de memória. Reduzir primeiro retenção de recursos opcionais e comparar paginação nos sensores.");
        if(extreme(15)>=10)line("- Memória dedicada alta. Comparar residência e transferências de texturas na mesma rota.");
        if(usable.Length==0)line("- Ainda não há janela em foco suficiente para sugerir um gargalo.");
        else{
            int gpu=usable.Count(x=>x[11]>=90 && x[7]*x[3]>=800);
            int cpu=usable.Count(x=>x[10]>=75 && x[11]<80);
            int spikes=usable.Count(x=>x[5]>45 && x[5]>x[4]*1.7);
            line("- GPU em carga alta em "+gpu+" amostras. Se recorrente, variar só a escala de renderização interna ou só o RT.");
            line("- CPU alta com menor carga gráfica em "+cpu+" amostras. Conferir preparo de comandos e paralelismo antes de alterar filas.");
            line("- P95 acima de 45 ms e 1,7 vezes a mediana em "+spikes+" amostras. Cruzar picos com esperas e pipelines. Não somar esperas que podem se sobrepor.");
        }
        line();
        line("## Eventos");line();
        var notes=File.ReadLines(Path.Combine(dir,"eventos.tsv")).Skip(1).Select(l=>l.Split('\t')).Where(f=>f.Length==3).ToArray();
        foreach(var a in notes.GroupBy(f=>f[1]))line("- "+a.Key+" · "+a.Count());
        line();
        line("Os tempos dos marcadores são os da coleta. Ver eventos.tsv para a ordem, quadros-*.csv para os eventos originais do Windows e sensores.csv para os contadores. Um pulso de cor é candidato a inspeção. — indica informação ausente.");
        return b.ToString();
    }
    internal static void Save(string dir,string removal=null){
        string name=Path.Combine(dir,"Resumo.md");
        if(File.Exists(name))name=Path.Combine(dir,"Resumo-"+DateTime.UtcNow.ToString("yyyyMMdd-HHmmss-fff")+".md");
        string report=Summarize(dir,removal);
        using(var f=new FileStream(name,FileMode.CreateNew,FileAccess.Write))
        using(var w=new StreamWriter(f,new UTF8Encoding(true)))w.Write(report);
    }
}
}
