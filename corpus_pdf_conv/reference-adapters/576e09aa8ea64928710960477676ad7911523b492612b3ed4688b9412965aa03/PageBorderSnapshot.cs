using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;
public static class PageBorderSnapshot {
    static object Get(object o,string n,params object[] a) => o.GetType().InvokeMember(n,n=="Item"?BindingFlags.InvokeMethod:BindingFlags.GetProperty,null,o,a);
    static void Release(object o) { if(o!=null&&Marshal.IsComObject(o))Marshal.FinalReleaseComObject(o); }
    public static object Capture(object document) {
        var result=new Dictionary<string,object>();object tables=null;
        try {
            tables=Get(document,"Tables");int count=Convert.ToInt32(Get(tables,"Count"));
            if(count!=1)throw new Exception("Expected one bounded table");
            var rows=new List<object>();
            for(int i=1;i<=count;i++) {
                object table=null,borders=null;
                try {
                    table=Get(tables,"Item",i);borders=Get(table,"Borders");
                    var row=new Dictionary<string,object>{{"table",i}};var edges=new List<object>();
                    foreach(int position in new[]{-1,-2,-3,-4,-5,-6}) {
                        object border=null;
                        try {
                            border=Get(borders,"Item",position);var edge=new Dictionary<string,object>{{"position",position}};
                            foreach(string property in new[]{"LineStyle","LineWidth","Color","Visible"})edge[property]=Get(border,property);
                            edges.Add(edge);
                        } finally {Release(border);}
                    }
                    row["edges"]=edges;rows.Add(row);
                } finally {Release(borders);Release(table);}
            }
            result["tables"]=rows;
        } catch(Exception e) {while(e.InnerException!=null)e=e.InnerException;result["error"]=e.ToString();}
        finally {Release(tables);}
        return result;
    }
}
