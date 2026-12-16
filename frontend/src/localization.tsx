import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";

export type AppLocale = "en" | "ar";

const arabic: Record<string, string> = {
  "Workspace": "مساحة العمل",
  "Workspace navigation": "التنقل في مساحة العمل",
  "More navigation and account": "المزيد والحساب",
  "Clients": "العملاء",
  "Appointments": "المواعيد",
  "Visits": "الزيارات",
  "Inventory": "المخزون",
  "Stock": "المخزون",
  "Point of sale": "نقطة البيع",
  "POS": "نقطة البيع",
  "Accounting": "المحاسبة",
  "Packages & loyalty": "الباقات والولاء",
  "Executive BI": "ذكاء الأعمال",
  "More": "المزيد",
  "Sign out": "تسجيل الخروج",
  "Language": "اللغة",
  "App language": "لغة التطبيق",
  "English": "الإنجليزية",
  "العربية": "العربية",
  "Back": "رجوع",
  "Back to clients": "العودة إلى العملاء",
  "← Back to workspace": "العودة إلى مساحة العمل",
  "Cancel": "إلغاء",
  "Close": "إغلاق",
  "Close dossier": "إغلاق الملف",
  "Save changes": "حفظ التغييرات",
  "Refresh": "تحديث",
  "Refresh records": "تحديث السجلات",
  "Add": "إضافة",
  "Record": "تسجيل",
  "Name": "الاسم",
  "Full name": "الاسم الكامل",
  "Phone": "الهاتف",
  "Email": "البريد الإلكتروني",
  "Amount": "المبلغ",
  "Date": "التاريخ",
  "From": "من",
  "Through": "إلى",
  "Today": "اليوم",
  "Day": "يوم",
  "30 days": "٣٠ يومًا",
  "60 days": "٦٠ يومًا",
  "90 days": "٩٠ يومًا",
  "Create": "إنشاء",
  "Create profile": "إنشاء ملف",
  "Profile unavailable": "الملف غير متاح",
  "Loading local records…": "جارٍ تحميل السجلات المحلية…",
  "Loading inventory…": "جارٍ تحميل المخزون…",
  "Loading protected profile…": "جارٍ تحميل الملف المحمي…",
  "No activity recorded.": "لا توجد أنشطة مسجلة.",
  "No appointments in this range.": "لا توجد مواعيد ضمن هذه الفترة.",
  "No active service blueprints are configured yet.": "لم يتم إعداد خدمات نشطة بعد.",
  "No active walk-ins.": "لا توجد زيارات مباشرة نشطة.",
  "No assets registered.": "لا توجد أصول مسجلة.",
  "No batch records for this product.": "لا توجد دفعات مسجلة لهذا المنتج.",
  "No package blueprints yet.": "لا توجد باقات محفوظة بعد.",
  "No saved formulas.": "لا توجد تركيبات محفوظة.",
  "No rollup rows are available.": "لا توجد بيانات ملخصة.",
  "RELATIONSHIP MANAGEMENT": "إدارة علاقات العملاء",
  "Offline · Changes stay on this device": "دون اتصال · تبقى التغييرات على هذا الجهاز",
  "Add client": "إضافة عميل",
  "Visible clients": "العملاء الظاهرون",
  "All records loaded": "تم تحميل جميع السجلات",
  "Active edition": "الإصدار النشط",
  "Polymorphic client workspace": "مساحة عمل مرنة للعملاء",
  "Client intelligence": "تحليلات العملاء",
  "Local hourly refresh": "تحديث محلي كل ساعة",
  "Search clients": "البحث عن العملاء",
  "Search a name — typos and Arabic variants supported": "ابحث بالاسم — يدعم الأخطاء الإملائية وصيغ الأسماء العربية",
  "Client": "العميل",
  "Relationship": "العلاقة",
  "Credit": "الائتمان",
  "Debt": "الدين",
  "Churn": "معدل فقدان العملاء",
  "Your client book starts here": "ابدأ سجل عملائك من هنا",
  "Add a client to begin building a private, local relationship history.": "أضف عميلًا لبدء إنشاء سجل علاقات خاص ومحلي.",
  "First name": "الاسم الأول",
  "Client code": "رمز العميل",
  "Signed in as": "تم تسجيل الدخول باسم",
  "Encrypted local vault": "خزنة محلية مشفرة",
  "Encrypted local storage": "تخزين محلي مشفر",
  "VISIT HISTORY": "سجل الزيارات",
  "TREATMENT HISTORY": "سجل العلاجات",
  "PURCHASE PATTERN": "نمط الشراء",
  "Activity history is unavailable:": "سجل النشاط غير متاح:",
  "Changes saved locally.": "تم حفظ التغييرات محليًا.",

  "LOCAL WORKSPACE": "مساحة العمل المحلية",
  "Welcome back": "مرحبًا بعودتك",
  "Sign in to unlock your encrypted client workspace.": "سجّل الدخول لفتح مساحة العملاء المشفرة.",
  "FIRST-TIME SETUP": "الإعداد الأول",
  "Create your owner account": "أنشئ حساب المالك",
  "This one-time setup is available only while the local user store is empty.": "يتوفر هذا الإعداد مرة واحدة فقط عندما يكون مخزن المستخدمين المحلي فارغًا.",
  "Username": "اسم المستخدم",
  "Master account password": "كلمة مرور الحساب الرئيسية",
  "Please wait…": "يرجى الانتظار…",
  "Create owner account": "إنشاء حساب المالك",
  "Unlock workspace": "فتح مساحة العمل",
  "First time here? Set up the owner account": "أول مرة هنا؟ أعدّ حساب المالك",
  "Return to sign in": "العودة إلى تسجيل الدخول",
  "Skip sign-in · Explore demo": "تجاوز تسجيل الدخول · استكشف العرض التجريبي",
  "Offline-first · Encrypted local storage": "يعمل دون اتصال أولًا · تخزين محلي مشفر",
  "private by design": "الخصوصية في صميم التصميم",
  "Owner account created. Sign in to continue.": "تم إنشاء حساب المالك. سجّل الدخول للمتابعة.",

  "RESOURCE ALLOCATION": "تخصيص الموارد",
  "Offline · UTC timeline": "دون اتصال · التوقيت العالمي المنسق",
  "Waiting room display": "شاشة غرفة الانتظار",
  "+ Book service": "+ حجز خدمة",
  "Scheduled": "المواعيد المجدولة",
  "Appointments in this range": "المواعيد ضمن هذه الفترة",
  "Active resources": "الموارد النشطة",
  "Staff, rooms and equipment": "الموظفون والغرف والمعدات",
  "Waiting queue": "قائمة الانتظار",
  "Priority-adjusted estimates": "تقديرات حسب الأولوية",
  "Week": "أسبوع",
  "Split staff": "تقسيم الموظفين",
  "Room matrix": "جدول الغرف",
  "Previous day": "اليوم السابق",
  "Next day": "اليوم التالي",
  "Calendar date in UTC": "تاريخ التقويم بالتوقيت العالمي",
  "Book appointment": "حجز موعد",
  "Schedule a service": "جدولة خدمة",
  "Estimated service minutes": "مدة الخدمة المقدرة بالدقائق",
  "Add walk-in": "إضافة زيارة مباشرة",

  "SUPPLY & TRACEABILITY": "الإمداد والتتبع",
  "Inventory control": "إدارة المخزون",
  "edition · fixed-point quantities · offline ledger": "الإصدار · كميات ثابتة الدقة · سجل دون اتصال",
  "Product": "المنتج",
  "＋ Product": "＋ منتج",
  "Receive batch": "استلام دفعة",
  "Active products": "المنتجات النشطة",
  "SKU and consumable catalog": "كتالوج وحدات التخزين والمواد الاستهلاكية",
  "Tracked batches": "الدفعات المتتبعة",
  "Selected product · all warehouses": "المنتج المحدد · جميع المستودعات",
  "Encrypted anomaly alerts": "تنبيهات الشذوذ المشفرة",
  "Modified Z-score above 3.5": "درجة Z المعدلة أعلى من ٣٫٥",
  "Stock & expiry": "المخزون والصلاحية",
  "Backbar & scale": "مخزون الاستخدام والميزان",
  "Blind stocktake": "جرد مخفي",
  "Forecast & alerts": "التنبؤ والتنبيهات",
  "Create a product to begin tracking inventory.": "أنشئ منتجًا لبدء تتبع المخزون.",
  "Start blind count": "بدء جرد مخفي",
  "Finalize and append adjustments": "إنهاء الجرد وإضافة التسويات",
  "Select product": "اختر منتجًا",
  "Select warehouse": "اختر مستودعًا",
  "Receive a traceable batch": "استلام دفعة قابلة للتتبع",
  "Lot / batch number": "رقم التشغيلة / الدفعة",
  "Expiry date": "تاريخ انتهاء الصلاحية",
  "Count without system quantity cues": "أدخل العدد دون إظهار الكمية المسجلة",
  "No encrypted anomaly alerts have been generated.": "لم يتم إنشاء تنبيهات شذوذ مشفرة.",

  "OFFLINE POINT OF SALE ·": "نقطة بيع دون اتصال ·",
  "Cashier workspace": "مساحة عمل أمين الصندوق",
  "Local fiscal ledger": "سجل مالي محلي",
  "REGISTER SESSION": "جلسة نقطة البيع",
  "Cash drawer": "درج النقود",
  "Session open": "الجلسة مفتوحة",
  "No active register": "لا توجد نقطة بيع نشطة",
  "New register name": "اسم نقطة البيع الجديدة",
  "Create register": "إنشاء نقطة بيع",
  "Register": "نقطة البيع",
  "Choose register": "اختر نقطة بيع",
  "Opening float": "رصيد افتتاحي",
  "Open shift": "بدء الوردية",
  "FISCAL IDENTITY": "البيانات الضريبية",
  "Receipt seller settings": "إعدادات البائع على الإيصال",
  "Seller name": "اسم البائع",
  "Tax registration number": "رقم التسجيل الضريبي",
  "ISO currency code": "رمز العملة وفق ISO",
  "Save fiscal settings": "حفظ الإعدادات الضريبية",
  "Scan a barcode or add a service to begin.": "امسح الرمز أو أضف خدمة للبدء.",
  "Add to cart": "أضف إلى السلة",
  "CURRENT CART": "السلة الحالية",
  "Subtotal before tax": "المجموع قبل الضريبة",
  "Tax": "الضريبة",
  "Total": "الإجمالي",
  "Tender": "الدفع",
  "Cash": "نقدًا",
  "Card": "بطاقة",
  "Split payment": "دفع مقسّم",
  "Create installment schedule for remaining balance": "إنشاء جدول أقساط للرصيد المتبقي",
  "Record invoice": "تسجيل الفاتورة",
  "Expected cash is never shown in this entry flow.": "لا يتم عرض النقد المتوقع في مسار الإدخال هذا.",

  "WABI FINANCE": "التمويل · وابي",
  "Accounting & controls": "المحاسبة والضوابط",
  "Overview": "نظرة عامة",
  "Cash flow": "التدفق النقدي",
  "Expenses & AP": "المصروفات والذمم الدائنة",
  "Ledger & Audit": "دفتر الأستاذ والتدقيق",
  "Fixed Assets": "الأصول الثابتة",
  "Reconciliation": "المطابقة",
  "Assets": "الأصول",
  "Liabilities": "الالتزامات",
  "Equity": "حقوق الملكية",
  "Cash movement this month": "حركة النقد هذا الشهر",
  "Revenue this month": "الإيرادات هذا الشهر",
  "Other income this month": "الإيرادات الأخرى هذا الشهر",
  "Net income this month": "صافي الدخل هذا الشهر",
  "PROFIT & LOSS": "الأرباح والخسائر",
  "Earnings bridge": "تحليل الأرباح",
  "Revenue": "الإيرادات",
  "Other income": "إيرادات أخرى",
  "Cost of goods sold": "تكلفة البضائع المباعة",
  "Operating expenses": "المصروفات التشغيلية",
  "Net income": "صافي الدخل",
  "DIMENSIONAL REPORTING": "التقارير حسب الأبعاد",
  "Cost-center profitability": "ربحية مراكز التكلفة",
  "GENERAL LEDGER": "دفتر الأستاذ العام",
  "Chart of accounts": "دليل الحسابات",
  "POSTED ACTIVITY": "القيود المسجلة",
  "Recent journal entries": "أحدث قيود اليومية",
  "No journal entries have been posted.": "لم يتم تسجيل أي قيود يومية.",

  "DEFERRED REVENUE · LOYALTY · YIELD": "الإيرادات المؤجلة · الولاء · التسعير",
  "Packages & Treasury": "الباقات والخزينة",
  "Offline · SQLCipher": "دون اتصال · SQLCipher",
  "Revenue sections": "أقسام الإيرادات",
  "Package builder": "منشئ الباقات",
  "Client wallets": "محافظ العملاء",
  "Gift cards & credit": "بطاقات الهدايا والائتمان",
  "Promotions & insights": "العروض والتحليلات",
  "Package blueprints": "قوالب الباقات",
  "Revenue recognition": "إثبات الإيرادات",
  "Revenue earned only on redemption": "تُثبت الإيرادات عند الاسترداد فقط",
  "Integrity": "السلامة",
  "Wallet state ratchets checked at redemption": "يتم التحقق من حالة المحفظة عند الاسترداد",
  "PERFORMANCE OBLIGATIONS": "التزامات الأداء",
  "Build a prepaid package": "إنشاء باقة مسبقة الدفع",
  "Package code": "رمز الباقة",
  "Package name": "اسم الباقة",
  "Business type": "نوع النشاط",
  "Bundle price (USD)": "سعر الباقة (دولار أمريكي)",
  "Validity (days)": "مدة الصلاحية (بالأيام)",
  "Permit partial cancellation refunds": "السماح باسترداد جزئي عند الإلغاء",
  "Service / product UUID": "معرّف الخدمة / المنتج",
  "Units": "الوحدات",
  "SSP per unit": "سعر البيع المستقل للوحدة",
  "Add obligation": "إضافة التزام",
  "Allocated obligation value:": "قيمة الالتزام المخصصة:",
  "Standalone total": "الإجمالي المستقل",
  "Allocated total": "الإجمالي المخصص",
  "Balanced · exact micros": "متوازن · وحدات دقيقة",
  "Check totals and inputs": "تحقق من الإجماليات والمدخلات",
  "Create deferred-revenue package": "إنشاء باقة إيرادات مؤجلة",
  "Saved packages": "الباقات المحفوظة",
  "Load wallets": "تحميل المحافظ",
  "Client UUID": "معرّف العميل",
  "Client verification proof": "إثبات التحقق من العميل",
  "Points adjustment": "تعديل النقاط",
  "Post auditable points event": "تسجيل حدث نقاط قابل للتدقيق",
  "Issue a voucher": "إصدار قسيمة",
  "Voucher type": "نوع القسيمة",
  "Value (USD)": "القيمة (دولار أمريكي)",
  "Issue invoice UUID": "معرّف فاتورة الإصدار",
  "Issue and secure voucher": "إصدار القسيمة وتأمينها",
  "Print gift card": "طباعة بطاقة الهدية",
  "Optimize eligible discounts": "تحسين الخصومات المؤهلة",
  "Refresh patterns & recommend": "تحديث الأنماط والتوصية",
  "Calculate time-based price": "حساب السعر حسب الوقت",

  "WABI · EXECUTIVE INTELLIGENCE": "وابي · ذكاء الأعمال التنفيذي",
  "Business command center": "مركز إدارة الأعمال",
  "Local analytics over signed, encrypted business records. Amounts are represented in USD micros.": "تحليلات محلية لسجلات أعمال موقعة ومشفرة. المبالغ ممثلة بوحدات الدولار الدقيقة.",
  "No verified daily rollups are available yet. The dashboard does not substitute sample values for missing business data.": "لا تتوفر ملخصات يومية موثقة بعد. لا تستبدل لوحة المعلومات البيانات المفقودة بقيم تجريبية.",
  "Net operating income": "صافي الدخل التشغيلي",
  "Net revenue": "صافي الإيرادات",
  "Match exceptions": "استثناءات المطابقة",
  "Quarantined AP records": "سجلات الذمم الدائنة المعزولة",
  "DLP alerts · 30 days": "تنبيهات منع تسرب البيانات · ٣٠ يومًا",
  "Tamper-evident audit events": "أحداث تدقيق تكشف العبث",
  "LIQUIDITY RISK · MONTE CARLO": "مخاطر السيولة · مونت كارلو",
  "Cash-flow fan chart": "مخطط توقعات التدفق النقدي",
  "Opening cash ($)": "النقد الافتتاحي ($)",
  "Fixed outflow/day ($)": "المصروفات الثابتة يوميًا ($)",
  "Horizon": "الفترة",
  "Run 10,000 paths": "تشغيل ١٠٬٠٠٠ مسار",
  "Run the simulator to calculate percentile bands and tail risk.": "شغّل المحاكي لحساب النطاقات المئوية ومخاطر الذيل.",
  "ACCOUNTS PAYABLE CONTROL": "ضوابط الذمم الدائنة",
  "Three-way match workbench": "مساحة عمل المطابقة الثلاثية",
  "PO unit price ($)": "سعر الوحدة في أمر الشراء ($)",
  "Invoice unit price ($)": "سعر الوحدة في الفاتورة ($)",
  "Ordered qty": "الكمية المطلوبة",
  "Received qty": "الكمية المستلمة",
  "Billed qty": "الكمية المفوترة",
  "Evaluate values": "تقييم القيم",
  "Supplier UUID": "معرّف المورد",
  "Unit cost ($)": "تكلفة الوحدة ($)",
  "Lead-time variance (days)": "تباين مدة التوريد (أيام)",
  "Freshness (%)": "الحداثة (%)",
  "Defect-free quality (%)": "الجودة الخالية من العيوب (%)",
  "Add supplier": "إضافة مورد",
  "Rank suppliers": "ترتيب الموردين",
  "COHORT RETENTION": "الاحتفاظ بالعملاء",
  "Kaplan–Meier survival": "تحليل البقاء كابلان–ماير",
  "INVENTORY & SERVICES": "المخزون والخدمات",
  "ABC–XYZ portfolio": "تصنيف المخزون ABC–XYZ",
  "Awaiting demand data": "بانتظار بيانات الطلب",
  "DATA LOSS PREVENTION": "منع تسرب البيانات",
  "Forensic security console": "لوحة الأمان الجنائي الرقمي",
  "OLAP · DAILY CONTRIBUTION": "التحليل متعدد الأبعاد · المساهمة اليومية",
  "Verified rollups": "الملخصات الموثقة",
  "Refresh today": "تحديث اليوم",

  "No matching workspace commands.": "لا توجد أوامر مطابقة لمساحات العمل.",
  "Find a workspace or type a command...": "ابحث عن مساحة عمل أو اكتب أمرًا...",
  "Search commands": "البحث في الأوامر",
  "Open client directory": "فتح دليل العملاء",
  "Clients and profiles": "العملاء والملفات",
  "Open appointments": "فتح المواعيد",
  "Bookings and waiting room": "الحجوزات وغرفة الانتظار",
  "Open inventory": "فتح المخزون",
  "Products, batches, and stock": "المنتجات والدفعات والمخزون",
  "Open point of sale": "فتح نقطة البيع",
  "Register and checkout": "نقطة البيع والدفع",
  "Open accounting": "فتح المحاسبة",
  "Journal, accounts, and finance": "دفتر اليومية والحسابات والتمويل",
  "Open packages and loyalty": "فتح الباقات والولاء",
  "Packages, vouchers, and rewards": "الباقات والقسائم والمكافآت",
  "Open executive overview": "فتح النظرة التنفيذية",
  "Analytics and business performance": "التحليلات وأداء الأعمال",
  "WORKSPACES": "مساحات العمل",
  "↑ ↓ navigate · ↵ open": "↑ ↓ للتنقل · ↵ للفتح",
  "Privacy screen active": "شاشة الخصوصية مفعلة",
  "Press Ctrl+Shift+L or Enter to reveal": "اضغط Ctrl+Shift+L أو Enter للإظهار",
  "Dismiss": "إغلاق",
};

interface Localization {
  locale: AppLocale;
  setLocale: (locale: AppLocale) => void;
  t: (value: string) => string;
}

const LocalizationContext = createContext<Localization | null>(null);

function readSavedLocale(): AppLocale {
  try {
    return window.localStorage.getItem("wabi-language") === "ar" ? "ar" : "en";
  } catch {
    return "en";
  }
}

function preserveWhitespace(value: string, translate: (text: string) => string) {
  const leading = value.match(/^\s*/)?.[0] ?? "";
  const trailing = value.match(/\s*$/)?.[0] ?? "";
  const end = value.length - trailing.length;
  const text = value.slice(leading.length, end).replace(/\s+/g, " ");
  return text ? `${leading}${translate(text)}${trailing}` : value;
}

type TranslationRecord = { source: string; output: string };
const translatedText = new WeakMap<Text, TranslationRecord>();
const translatedAttributes = new WeakMap<Element, Map<string, TranslationRecord>>();
const translatableAttributes = ["aria-label", "aria-description", "alt", "placeholder", "title"];

function localizeText(node: Text, translate: (value: string) => string) {
  const current = node.nodeValue ?? "";
  const previous = translatedText.get(node);
  const source = previous && current === previous.output ? previous.source : current;
  const output = preserveWhitespace(source, translate);
  translatedText.set(node, { source, output });
  if (current !== output) node.nodeValue = output;
}

function localizeAttribute(
  element: Element,
  name: string,
  translate: (value: string) => string,
) {
  const current = element.getAttribute(name);
  if (current === null) return;
  let records = translatedAttributes.get(element);
  if (!records) {
    records = new Map();
    translatedAttributes.set(element, records);
  }
  const previous = records.get(name);
  const source = previous && current === previous.output ? previous.source : current;
  const output = preserveWhitespace(source, translate);
  records.set(name, { source, output });
  if (current !== output) element.setAttribute(name, output);
}

function localizeSubtree(root: Node, translate: (value: string) => string) {
  if (root.nodeType === Node.TEXT_NODE) {
    const parentTag = root.parentElement?.tagName;
    if (parentTag !== "SCRIPT" && parentTag !== "STYLE" && parentTag !== "TEXTAREA") {
      localizeText(root as Text, translate);
    }
    return;
  }
  if (root.nodeType !== Node.ELEMENT_NODE && root.nodeType !== Node.DOCUMENT_FRAGMENT_NODE) return;

  if (root instanceof Element) {
    for (const name of translatableAttributes) localizeAttribute(root, name, translate);
    if (["SCRIPT", "STYLE", "TEXTAREA"].includes(root.tagName)) return;
  }

  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  let node = walker.nextNode();
  while (node) {
    const parentTag = node.parentElement?.tagName;
    if (parentTag !== "SCRIPT" && parentTag !== "STYLE" && parentTag !== "TEXTAREA") {
      localizeText(node as Text, translate);
    }
    node = walker.nextNode();
  }
  if (root instanceof Element) {
    for (const element of root.querySelectorAll(translatableAttributes.map((name) => `[${name}]`).join(","))) {
      for (const name of translatableAttributes) localizeAttribute(element, name, translate);
    }
  }
}

export function LocalizationProvider({ children }: { children: ReactNode }) {
  const [locale, setLocale] = useState<AppLocale>(readSavedLocale);
  const t = useCallback(
    (value: string) => (locale === "ar" ? arabic[value] ?? value : value),
    [locale],
  );
  const value = useMemo(() => ({ locale, setLocale, t }), [locale, t]);

  useEffect(() => {
    document.documentElement.lang = locale;
    document.documentElement.dir = locale === "ar" ? "rtl" : "ltr";
    try {
      window.localStorage.setItem("wabi-language", locale);
    } catch {
      // The language remains active for this session if storage is unavailable.
    }
    localizeSubtree(document.body, t);
    const observer = new MutationObserver((mutations) => {
      for (const mutation of mutations) {
        if (mutation.type === "characterData") {
          if (mutation.target instanceof Text) localizeText(mutation.target, t);
        } else if (mutation.type === "attributes" && mutation.target instanceof Element && mutation.attributeName) {
          localizeAttribute(mutation.target, mutation.attributeName, t);
        } else {
          for (const node of mutation.addedNodes) localizeSubtree(node, t);
        }
      }
    });
    observer.observe(document.body, {
      attributes: true,
      attributeFilter: translatableAttributes,
      characterData: true,
      childList: true,
      subtree: true,
    });
    return () => observer.disconnect();
  }, [locale, t]);

  return (
    <LocalizationContext.Provider value={value}>
      {children}
    </LocalizationContext.Provider>
  );
}

export function useLocalization() {
  const localization = useContext(LocalizationContext);
  if (!localization) throw new Error("useLocalization must be used inside LocalizationProvider.");
  return localization;
}

export function LanguagePicker({ className = "" }: { className?: string }) {
  const { locale, setLocale, t } = useLocalization();
  return (
    <label className={`language-picker ${className}`.trim()}>
      <span aria-hidden="true">◎</span>
      <span className="sr-only">{t("App language")}</span>
      <select
        aria-label={t("App language")}
        onChange={(event) => {
          if (event.target.value === "en" || event.target.value === "ar") {
            setLocale(event.target.value);
          }
        }}
        value={locale}
      >
        <option value="en">English</option>
        <option value="ar">العربية</option>
      </select>
    </label>
  );
}
