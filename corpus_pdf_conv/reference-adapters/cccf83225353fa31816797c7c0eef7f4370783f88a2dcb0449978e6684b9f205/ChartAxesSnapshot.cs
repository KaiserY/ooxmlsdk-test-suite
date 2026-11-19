using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;

public static class ChartAxesSnapshot {
    static object Get(object value, string name, params object[] args) => value.GetType().InvokeMember(
        name, name == "Item" ? BindingFlags.InvokeMethod : BindingFlags.GetProperty,
        null, value, args);
    static object Call(object value, string name, params object[] args) => value.GetType().InvokeMember(
        name, BindingFlags.InvokeMethod, null, value, args);
    static string Error(Exception e) {
        while(e.InnerException != null) e=e.InnerException;
        return e.GetType().Name+": "+e.Message;
    }
    static void Release(object value) {
        if(value != null && Marshal.IsComObject(value)) {
            try { Marshal.FinalReleaseComObject(value); } catch {}
        }
    }
    static Dictionary<string,object> Props(object value, params string[] names) {
        var r=new Dictionary<string,object>();
        foreach(var name in names) {
            try { r[name]=Get(value,name); }
            catch(Exception e) { r[name]=new Dictionary<string,object>{{"error",Error(e)}}; }
        }
        return r;
    }
    static object AxisTitle(object axis) {
        object title=null,font=null,format=null,frame=null;
        var row=new Dictionary<string,object>();
        try {
            title=Get(axis,"AxisTitle");
            row["bounds"]=Props(title,"Left","Top","Width","Height","Orientation","Text");
            font=Get(title,"Font");row["font"]=Props(font,"Name","Size");
            try {
                format=Get(title,"Format");frame=Get(format,"TextFrame2");
                row["frame"]=Props(frame,"WordWrap","VerticalAnchor","AutoSize","MarginLeft","MarginRight","MarginTop","MarginBottom");
            } catch(Exception e) {row["frame_error"]=Error(e);}
        } catch(Exception e) {row["error"]=Error(e);}
        finally {Release(frame);Release(format);Release(font);Release(title);}
        return row;
    }
    static object TitleSnapshot(object title) {
        object font=null,format=null,frame=null;
        var row=Props(title,"Left","Top","Width","Height","Orientation");
        try {
            font=Get(title,"Font");row["font"]=Props(font,"Name","Size");
            format=Get(title,"Format");frame=Get(format,"TextFrame2");
            row["frame"]=Props(frame,"WordWrap","MarginLeft","MarginRight","MarginTop","MarginBottom");
        } catch(Exception e) {row["error"]=Error(e);}
        finally {Release(frame);Release(format);Release(font);}
        return row;
    }
    public static object[] Capture(object document) {
        var rows=new List<object>();object shapes=null;
        try {
            shapes=Get(document,"InlineShapes");int count=Convert.ToInt32(Get(shapes,"Count"));
            for(int index=1;index<=count;index++) {
                object shape=null,chart=null,range=null,area=null,plot=null,title=null;
                object cat=null,val=null,labels=null,font=null;
                var row=new Dictionary<string,object>{{"index",index}};rows.Add(row);
                try {
                    shape=Get(shapes,"Item",index);chart=Get(shape,"Chart");range=Get(shape,"Range");
                    row["shape"]=Props(shape,"Width","Height","AlternativeText");
                    row["page"]=Get(range,"Information",3);
                    area=Get(chart,"ChartArea");plot=Get(chart,"PlotArea");
                    if(Convert.ToBoolean(Get(chart,"HasTitle"))) {title=Get(chart,"ChartTitle");row["title"]=Get(title,"Text");row["chart_title"]=TitleSnapshot(title);}row["area"]=Props(area,"Left","Top","Width","Height");
                    row["plot"]=Props(plot,"Left","Top","Width","Height","InsideLeft","InsideTop","InsideWidth","InsideHeight");
                    cat=Call(chart,"Axes",1,1);val=Call(chart,"Axes",2,1);
                    row["category_axis"]=Props(cat,"Type","AxisGroup","Left","Top","Width","Height","TickLabelPosition","Crosses","CrossesAt","ReversePlotOrder");
                    row["axis_title"]=AxisTitle(val);row["value_axis"]=Props(val,"Type","AxisGroup","Left","Top","Width","Height","MinimumScale","MaximumScale","MajorUnit","Crosses","CrossesAt");
                    labels=Get(cat,"TickLabels");font=Get(labels,"Font");
                    row["labels"]=Props(labels,"Orientation","Offset","Alignment","ReadingOrder");
                    row["font"]=Props(font,"Name","Size");
                    object format=null,textFrame=null;
                    try {
                        format=Get(labels,"Format");textFrame=Get(format,"TextFrame2");
                        row["label_frame"]=Props(textFrame,"WordWrap","VerticalAnchor","MarginLeft","MarginRight","MarginTop","MarginBottom","AutoSize");
                    } catch(Exception e) { row["label_frame_error"]=Error(e); }
                    finally {Release(textFrame);Release(format);}
                } catch(Exception e) { row["error"]=Error(e); }
                finally { foreach(var value in new[]{font,labels,val,cat,title,plot,area,range,chart,shape}) Release(value); }
            }
        } finally {Release(shapes);}
        return rows.ToArray();
    }
}
