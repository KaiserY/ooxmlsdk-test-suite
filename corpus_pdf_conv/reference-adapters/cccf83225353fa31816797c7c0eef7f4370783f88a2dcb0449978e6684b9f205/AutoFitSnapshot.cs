using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.InteropServices;
public static class AutoFitSnapshot {
 static object Get(object o,string n,params object[] a){return o.GetType().InvokeMember(n,n=="Item"?BindingFlags.InvokeMethod:BindingFlags.GetProperty,null,o,a);}
 static void Release(object o){if(o!=null&&Marshal.IsComObject(o))Marshal.FinalReleaseComObject(o);}
 static object Read(object o,string n){try{return Get(o,n);}catch(Exception e){while(e.InnerException!=null)e=e.InnerException;return new Dictionary<string,object>{{"error",e.Message}};}}
 static void CaptureShapes(object shapes,string story,List<object> rows){
  for(int i=1;i<=Convert.ToInt32(Get(shapes,"Count"));i++){
   object shape=null,tf=null,tr=null,range=null,font=null;
   try{shape=Get(shapes,"Item",i);tf=Get(shape,"TextFrame");tr=Get(tf,"TextRange");font=Get(tr,"Font");range=Get(tr,"Duplicate");int start=Convert.ToInt32(Get(tr,"Start"));range.GetType().InvokeMember("SetRange",BindingFlags.InvokeMethod,null,range,new object[]{start,start+1});var r=new Dictionary<string,object>{{"story",story},{"text",Get(tr,"Text")},{"autosize",Read(tf,"AutoSize")},{"word_wrap",Read(tf,"WordWrap")},{"font",Read(font,"Name")},{"size",Read(font,"Size")},{"page",Get(range,"Information",3)},{"text_x",Get(range,"Information",5)},{"text_y",Get(range,"Information",6)}};foreach(string name in new[]{"Name","Width","Height","Left","Top","RelativeHorizontalPosition","RelativeVerticalPosition"})r[name]=Read(shape,name);rows.Add(r);}
   finally{Release(font);Release(range);Release(tr);Release(tf);Release(shape);}
  }
 }
 public static object Capture(object doc){
  var rows=new List<object>();object shapes=null,sections=null,sec=null,headers=null,header=null,range=null,hs=null;
  try{if(true){sections=Get(doc,"Sections");sec=Get(sections,"Item",1);headers=Get(sec,"Headers");header=Get(headers,"Item",1);range=Get(header,"Range");hs=Get(range,"ShapeRange");CaptureShapes(hs,"header",rows);}}
  finally{Release(hs);Release(range);Release(header);Release(headers);Release(sec);Release(sections);Release(shapes);}
  return rows;
 }
}
