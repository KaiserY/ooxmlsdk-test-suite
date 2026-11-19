using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;

// Read after fixed-format export. Reuses AutoFitSnapshot's COM access route.
public static class NativeChartSnapshot {
    static object Get(object o, string name, params object[] args) {
        return o.GetType().InvokeMember(name, name == "Item" ? BindingFlags.InvokeMethod : BindingFlags.GetProperty, null, o, args);
    }
    static void Release(object o) { if (o != null && Marshal.IsComObject(o)) Marshal.ReleaseComObject(o); }
    static object Read(object o, string name) {
        try { var value = Get(o, name); return value is float ? (object)Convert.ToDouble(value) : value; }
        catch (Exception e) { while (e.InnerException != null) e = e.InnerException; return "ERROR: " + e.Message; }
    }
    static Dictionary<string, object> Props(object o, params string[] names) {
        var r = new Dictionary<string, object>(); foreach (var name in names) r[name] = Read(o, name); return r;
    }
    public static void ApplyBeforeExport(object document, string mode) {
        if (mode != "none") throw new Exception("This observer only accepts no mutation before export");
    }
    static object Tables(object range) {
        var result = new List<object>(); object tables = null;
        try {
            tables = Get(range, "Tables");
            for (int i = 1; i <= Convert.ToInt32(Get(tables, "Count")); i++) {
                object table = null, rows = null;
                try {
                    table = Get(tables, "Item", i); rows = Get(table, "Rows");
                    var info = Props(table, "PreferredWidth", "PreferredWidthType", "LeftPadding", "RightPadding", "Spacing", "AllowAutoFit");
                    info["position"] = Props(rows, "WrapAroundText", "HorizontalPosition", "VerticalPosition", "RelativeHorizontalPosition", "RelativeVerticalPosition", "DistanceTop", "DistanceBottom", "DistanceLeft", "DistanceRight"); info["row_count"] = Get(rows, "Count"); var samples = new List<object>(); info["rows"] = samples;
                    for (int y = 1; y <= Math.Min(20, Convert.ToInt32(Get(rows, "Count"))); y++) {
                        object row = null, cells = null;
                        try {
                            row = Get(rows, "Item", y); cells = Get(row, "Cells"); var rowInfo = Props(row, "Height", "HeightRule", "LeftIndent");
                            var cols = new List<object>(); rowInfo["cells"] = cols; samples.Add(rowInfo);
                            for (int x = 1; x <= Convert.ToInt32(Get(cells, "Count")); x++) {
                                object cell = null, text = null;
                                try {
                                    cell = Get(cells, "Item", x); text = Get(cell, "Range");
                                    var c = Props(cell, "Width", "PreferredWidth", "PreferredWidthType", "LeftPadding", "RightPadding", "RowIndex", "ColumnIndex");
                                    c["text"] = Get(text, "Text");
                                    c["x"] = Convert.ToDouble(Get(text, "Information", 5)); c["y"] = Convert.ToDouble(Get(text, "Information", 6)); cols.Add(c);
                                } finally { Release(text); Release(cell); }
                            }
                        } finally { Release(cells); Release(row); }
                    }
                    result.Add(info);
                } finally { Release(rows); Release(table); }
            }
        } finally { Release(tables); }
        return result;
    }
    static void Shapes(object shapes, string story, List<object> result) {
        for (int i = 1; i <= Convert.ToInt32(Get(shapes, "Count")); i++) {
            object shape = null, children = null, frame = null, text = null;
            try {
                shape = Get(shapes, "Item", i); int type = Convert.ToInt32(Get(shape, "Type"));
                var row = Props(shape, "Name", "Type", "Left", "Top", "Width", "Height", "WidthRelative", "HeightRelative", "RelativeHorizontalSize", "RelativeVerticalSize", "RelativeHorizontalPosition", "RelativeVerticalPosition"); row["story"] = story + "/" + i; result.Add(row);
                if (type == 6 || type == 20) {
                    children = Get(shape, type == 6 ? "GroupItems" : "CanvasItems"); Shapes(children, story + "/" + i, result); continue;
                }
                row["text_frame"]="not_observed_geometry_only";
            } finally { Release(text); Release(frame); Release(children); Release(shape); }
        }
    }
    static object InlinePictures(object document) {
        var result = new List<object>(); object shapes = null;
        try { shapes = Get(document, "InlineShapes");
            for(int i=1;i<=Convert.ToInt32(Get(shapes,"Count"));i++) {
                object shape=null,range=null,font=null;
                try { shape=Get(shapes,"Item",i); range=Get(shape,"Range"); font=Get(range,"Font");
                    var row=Props(shape,"Type","Width","Height"); row["font"]=Props(font,"Name","Size","Position");
                    row["range_x"]=Get(range,"Information",5); row["range_y"]=Get(range,"Information",6);result.Add(row);
                } finally { Release(font); Release(range); Release(shape); }
            }
        } finally { Release(shapes); }
        return result;
    }
    static void HeaderShapes(object document, List<object> result) {
        object sections=null;
        try { sections=Get(document,"Sections");
            for(int i=1;i<=Convert.ToInt32(Get(sections,"Count"));i++) {
                object section=null,headers=null;
                try { section=Get(sections,"Item",i);headers=Get(section,"Headers");
                    for(int j=1;j<=Convert.ToInt32(Get(headers,"Count"));j++) {
                        object header=null,shapes=null;
                        try {header=Get(headers,"Item",j);if(!Convert.ToBoolean(Get(header,"Exists")))continue;shapes=Get(header,"Shapes");Shapes(shapes,"header"+i+"/"+j,result);}
                        finally {Release(shapes);Release(header);}
                    }
                } finally {Release(headers);Release(section);}
            }
        } finally {Release(sections);}
    }
    static object BreakState(object document) {
        var result=Props(document,"CompatibilityMode");
        result["split_page_break_and_paragraph_mark"]=Get(document,"Compatibility",60);
        object content=null,paras=null;
        try {
            content=Get(document,"Content");result["pages"]=Get(content,"Information",4);
            result["word_open_xml"]=Get(content,"WordOpenXML");paras=Get(content,"Paragraphs");
            var rows=new List<object>();result["paragraphs"]=rows;
            for(int i=1;i<=Convert.ToInt32(Get(paras,"Count"));i++) {
                object para=null,range=null;
                try {para=Get(paras,"Item",i);range=Get(para,"Range");
                    rows.Add(new Dictionary<string,object>{{"text",Get(range,"Text")},{"page",Get(range,"Information",3)},{"y",Get(range,"Information",6)}});
                }finally{Release(range);Release(para);}
            }
        } finally {Release(paras);Release(content);}
        return result;
    }
    public static object Capture(object document) {
        var result = new List<object>(); object shapes = null, content = null, bodyTables = null;
        try { shapes = Get(document, "Shapes"); Shapes(shapes, "body", result); content = Get(document, "Content"); bodyTables = Tables(content); HeaderShapes(document,result); }
        finally { Release(content); Release(shapes); }
        return new Dictionary<string, object> { { "observed_after_export", true }, { "break_state", BreakState(document) }, { "shapes", result }, { "body_tables", bodyTables }, { "inline_shapes", InlinePictures(document) } };
    }
}
