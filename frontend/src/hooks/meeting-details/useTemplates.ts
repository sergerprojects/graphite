import { useLiveContent } from '@/lib/live-content';
import { useState, useEffect, useCallback } from 'react';
import { invoke as invokeTauri } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import Analytics from '@/lib/analytics';
import { DEFAULT_SUMMARY_TEMPLATE } from '@/lib/saved-summary';

export function useTemplates() {
  const [availableTemplates, setAvailableTemplates] = useState<Array<{
    id: string;
    name: string;
    description: string;
  }>>([]);
  const [selectedTemplate, setSelectedTemplate] = useState(DEFAULT_SUMMARY_TEMPLATE);

  const revision = useLiveContent()?.revision;
  useEffect(() => {
    let active = true;
    const fetchTemplates = async () => {
      try {
        const templates = await invokeTauri('api_list_templates') as Array<{
          id: string;
          name: string;
          description: string;
        }>;
        if (!active) return;
        setAvailableTemplates(templates);
        setSelectedTemplate(previous => templates.some(t => t.id === previous) ? previous : DEFAULT_SUMMARY_TEMPLATE);
      } catch (error) {
        console.error('Failed to fetch templates:', error);
      }
    };
    void fetchTemplates();
    return () => { active = false; };
  }, [revision]);

  // Handle template selection
  const handleTemplateSelection = useCallback((templateId: string, templateName: string) => {
    setSelectedTemplate(templateId);
    toast.success('Template selected', {
      description: `Using "${templateName}" template for summary generation`,
    });
    Analytics.trackFeatureUsed('template_selected');
  }, []);

  return {
    availableTemplates,
    selectedTemplate,
    handleTemplateSelection,
  };
}
