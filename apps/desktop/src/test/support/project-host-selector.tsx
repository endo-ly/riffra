import { useState } from 'react';
import { ProjectHostSelector } from '@/features/project/ProjectHostSelector';

export function ControlledProjectHostSelector() {
  const [open, setOpen] = useState(false);
  return <ProjectHostSelector open={open} onOpenChange={setOpen} />;
}
